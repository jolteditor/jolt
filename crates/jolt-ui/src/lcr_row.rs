// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/dsl/listCellRenderer/LcrRow.kt
// - platform/platform-api/src/com/intellij/ui/dsl/listCellRenderer/LcrInitParams.kt
// - platform/platform-impl/src/com/intellij/ui/dsl/listCellRenderer/impl/LcrRowImpl.kt
// - platform/platform-impl/src/com/intellij/ui/dsl/listCellRenderer/impl/LcrIconImpl.kt
// - platform/platform-impl/src/com/intellij/ui/dsl/listCellRenderer/impl/LcrSimpleColoredTextImpl.kt
// - platform/platform-impl/src/com/intellij/ui/dsl/listCellRenderer/impl/LcrSwitchImpl.kt
// - platform/platform-api/src/com/intellij/ui/dsl/gridLayout/impl/GridImpl.kt
// - platform/platform-api/src/com/intellij/ui/dsl/gridLayout/impl/ColumnsSizeCalculator.kt

//! A list's row made of cells (`listCellRenderer`): icons, texts and switches beside each other.
//!
//! ```ignore
//! LcrRow::new(row.into(), cx).icon("expui/general/settings.svg").text("Settings").gray("⌘,").align(Align::Right)
//! ```

use std::ops::Range;
use std::rc::Rc;

use gpui::{AnyElement, App, Context, Hsla, IntoElement as _, ParentElement as _, SharedString, Styled as _, Window, div, px};

use crate::ActiveTheme as _;
use crate::badge::AnyIcon;
use crate::colored_text::{CellFont, ColoredCell, Fragment, ICON_SIZE, TEXT_BORDER, WaveColor, fragments_width_in};
use crate::jb_list::{self, JbList, ListRow, RowColors};
use crate::list_popup::CustomRow;
use crate::on_off_button::{self, OnOffButton};
use crate::tree::CellPainter;

/// `LcrRowImpl.DEFAULT_GAP`.
pub const GAP: f32 = 6.;
/// The room above a text's cell (`applyCellConstraints`), which is centered with it.
const TEXT_TOP_GAP: i32 = 1;

/// What a row's cells depend on.
#[derive(Clone, Copy, Debug)]
pub struct RowState {
    pub is_selected: bool,
    /// Whether the list has the focus, as a combo box's popup always does.
    pub is_focused: bool,
    pub is_enabled: bool,
}

impl RowState {
    pub fn of(row: &ListRow) -> Self {
        Self { is_selected: row.is_selected, is_focused: row.is_focused, is_enabled: row.is_enabled }
    }
}

/// Where a cell is in the room that is left over, which it takes (`LcrInitParams.Align`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone)]
enum Content {
    /// The icon, and whether it is one of something disabled (`IconLoader.getDisabledIcon`).
    Icon(AnyIcon, bool),
    /// An icon's room (`EmptyIcon`).
    NoIcon,
    Text {
        fragment: Fragment,
        font: Option<CellFont>,
        matches: Vec<Range<usize>>,
    },
    Switch(bool),
}

#[derive(Clone)]
struct Cell {
    content: Content,
    align: Option<Align>,
    /// The room before it.
    gap: f32,
}

/// A cell's place in the row's content.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

#[derive(Clone)]
pub struct LcrRow {
    cells: Vec<Cell>,
    next_gap: f32,
    state: RowState,
    foreground: Hsla,
    gray: Hsla,
    /// The least height, or none for one by the cells (`rowHeight`).
    height: Option<f32>,
    colors: RowColors,
}

impl LcrRow {
    pub fn new(state: RowState, cx: &App) -> Self {
        let theme = cx.theme();
        let foreground = match state.is_selected {
            true => jb_list::selection_foreground(theme, state.is_focused),
            false => theme.color_or("List.foreground", 0xDFE1E5),
        };
        // `NamedColorUtil.getInactiveTextColor`.
        let gray = theme.color_or("Component.infoForeground", 0x868A91);
        let height = Some(crate::current_theme::list::row_height(theme).into());
        Self { cells: Vec::new(), next_gap: 0., state, foreground, gray, height, colors: RowColors::default() }
    }

    /// The color of a text that has none of its own, by whether the row is selected.
    pub fn foreground(&self) -> Hsla {
        self.foreground
    }

    /// `rowHeight = null`: two pixels more than the tallest cell.
    pub fn with_own_height(mut self) -> Self {
        self.height = None;
        self
    }

    /// What the row is painted on, behind its selection.
    pub fn background(mut self, color: Hsla) -> Self {
        self.colors.background = Some(color);
        self
    }

    /// The selection's color, where it isn't the list's.
    pub fn selection_color(mut self, color: Hsla) -> Self {
        self.colors.selection = Some(color);
        self
    }

    fn add(mut self, content: Content) -> Self {
        let gap = if self.cells.is_empty() { 0. } else { self.next_gap };
        self.cells.push(Cell { content, align: None, gap });
        self.next_gap = GAP;
        self
    }

    /// A file of an icon set, or a [`Badge`](crate::badge::Badge).
    pub fn icon(self, icon: impl Into<AnyIcon>) -> Self {
        self.add(Content::Icon(icon.into(), false))
    }

    /// Keeps the room of an icon.
    pub fn no_icon(self) -> Self {
        self.add(Content::NoIcon)
    }

    /// Whether the last icon is gray, in a list that isn't disabled.
    pub fn grayed(mut self, grayed: bool) -> Self {
        if let Some(Cell { content: Content::Icon(_, is_grayed), .. }) = self.cells.last_mut() {
            *is_grayed = grayed;
        }
        self
    }

    pub fn text(self, text: impl Into<SharedString>) -> Self {
        let color = self.foreground;
        self.fragment(Fragment::new(text, color))
    }

    /// A text that says less than the others (`greyForeground`), and is as gray in a selected row.
    pub fn gray(self, text: impl Into<SharedString>) -> Self {
        let color = self.gray;
        self.fragment(Fragment::new(text, color))
    }

    /// A text with a style (`attributes`). Its color shows only in a row that isn't selected.
    pub fn fragment(self, fragment: Fragment) -> Self {
        self.add(Content::Text { fragment, font: None, matches: Vec::new() })
    }

    pub fn switch(self, is_on: bool) -> Self {
        self.add(Content::Switch(is_on))
    }

    /// Has the last cell take the room that is left over, and shows it there. Several share it.
    pub fn align(mut self, align: Align) -> Self {
        if let Some(cell) = self.cells.last_mut() {
            cell.align = Some(align);
        }
        self
    }

    /// The last text's font.
    pub fn font(mut self, own: CellFont) -> Self {
        if let Some(Cell { content: Content::Text { font, .. }, .. }) = self.cells.last_mut() {
            *font = Some(own);
        }
        self
    }

    /// Marks what is searched for in the last text (`speedSearch`).
    pub fn matches(mut self, ranges: &[Range<usize>]) -> Self {
        if let Some(Cell { content: Content::Text { matches, .. }, .. }) = self.cells.last_mut() {
            *matches = ranges.to_vec();
        }
        self
    }

    /// Puts the next cell right after the last one (`Gap.NONE`).
    pub fn no_gap(mut self) -> Self {
        self.next_gap = 0.;
        self
    }

    /// The row that `build` makes as one of a popup's list.
    pub fn in_popup(build: impl Fn(RowState, &App) -> Self + 'static, window: &Window, cx: &App) -> CustomRow {
        let state = |is_selected| RowState { is_selected, is_focused: true, is_enabled: true };
        let row = build(state(false), cx);
        let (background, selection) = (row.colors.background, build(state(true), cx).colors.selection);
        // `WideSelectionListUI` makes no row lower than the list's usual ones.
        let height = row.height(window, cx).max(crate::current_theme::list::row_height(cx.theme()).into());
        let width = row.width(window, cx);
        let render = move |is_selected, window: &mut Window, cx: &mut App| build(state(is_selected), cx).painter()(window, cx);
        CustomRow { height, width, selection, inset: None, background, render: Rc::new(render) }
    }

    /// A list of `count` items whose rows `build` makes from their places.
    pub fn list(count: usize, build: impl Fn(usize, RowState, &App) -> Self + 'static, cx: &mut Context<JbList>) -> JbList {
        let build = Rc::new(move |row: &ListRow, cx: &App| build(row.item, RowState::of(row), cx));
        let (painter, colors) = (build.clone(), build.clone());
        let height = crate::current_theme::list::row_height(cx.theme()).into();
        let mut list = JbList::new(count, height, move |row, _, cx| painter(row, cx).painter(), cx).with_panel_rows();
        list.set_row_colors(move |row, cx| colors(row, cx).colors);
        list.set_cell_width(move |row, window, cx| build(row, cx).width(window, cx));
        list
    }

    /// `calculateAttributes`: the color that a text has in place of its `own`, which a wave under it has too then.
    fn color_for(&self, own: Hsla, cx: &App) -> Option<Hsla> {
        let theme = cx.theme();
        if !self.state.is_enabled {
            return Some(theme.color_chain(&["Label.disabledForeground", "Label.disabledText"], 0x5A5D63));
        }
        let is_forced = self.state.is_focused && theme.bool("Component.forceFocusedSelectionForeground", false);
        (self.state.is_selected && (is_forced || own != self.gray)).then_some(self.foreground)
    }

    /// A cell's size, and how far down its text's baseline is.
    fn size(cell: &Cell, window: &Window, cx: &App) -> (f32, i32, Option<i32>) {
        match &cell.content {
            Content::NoIcon => (ICON_SIZE, ICON_SIZE as i32, None),
            Content::Icon(icon, _) => {
                let size = icon.size(window, cx);
                (size.width, size.height as i32, None)
            }
            Content::Switch(_) => (on_off_button::WIDTH, on_off_button::HEIGHT as i32, None),
            Content::Text { fragment, font, .. } => {
                let font = font.clone().unwrap_or_else(|| CellFont::label(cx.theme().ui_font_size, cx));
                let metrics = font.metrics(fragment.weight, cx);
                let height = metrics.height + 2 * TEXT_BORDER as i32;
                let width = fragments_width_in(std::slice::from_ref(fragment), &font, window).ceil();
                (width, height, Some(metrics.colored_component_baseline(height)))
            }
        }
    }

    fn insets(cx: &App) -> (f32, f32) {
        let theme = cx.theme();
        let inner = theme.insets("Popup.Selection.innerInsets", crate::Insets::new(0, 8, 0, 8));
        let side = theme.int("Popup.Selection.leftRightInset", 8) as f32;
        (side + f32::from(inner.left), side + f32::from(inner.right))
    }

    /// The width that it would like in a list, with the list's room at the sides.
    pub fn width(&self, window: &Window, cx: &App) -> f32 {
        let (left, right) = Self::insets(cx);
        left + self.cells.iter().map(|cell| cell.gap + Self::size(cell, window, cx).0).sum::<f32>() + right
    }

    pub fn height(&self, window: &Window, cx: &App) -> f32 {
        let theme = cx.theme();
        let of_cell = |cell: &Cell| match &cell.content {
            Content::Text { fragment, font, .. } => {
                let font = font.clone().unwrap_or_else(|| CellFont::label(theme.ui_font_size, cx));
                font.metrics(fragment.weight, cx).height as f32
            }
            _ => Self::size(cell, window, cx).1 as f32,
        };
        self.height.unwrap_or_else(|| self.cells.iter().map(of_cell).fold(0., f32::max) + 2.)
    }

    /// `GridImpl`: where the cells are in `width` by `height`. The aligned ones take what is left over, or give what is missing even if
    /// they haven't got it, so that the ones after them lie over those before. The texts are on one baseline.
    fn places(cells: &[(Option<Align>, f32, (f32, i32, Option<i32>))], width: f32, height: i32) -> Vec<Place> {
        let left_over = width - cells.iter().map(|(_, gap, size)| gap + size.0).sum::<f32>();
        let mut sharing = cells.iter().filter(|(align, ..)| align.is_some()).count() as i32;
        let mut left_over = left_over as i32;
        let above = cells.iter().filter_map(|(.., size)| size.2.map(|baseline| TEXT_TOP_GAP + baseline)).max().unwrap_or(0);
        let below = cells.iter().filter_map(|(.., size)| size.2.map(|baseline| size.1 - baseline)).max().unwrap_or(0);
        let line = above + (height - above - below) / 2;
        let mut column = 0.;
        let place = |&(align, gap, (wanted, tall, baseline)): &(Option<Align>, f32, (f32, i32, Option<i32>))| {
            let mut room = wanted;
            if align.is_some() {
                let share = left_over / sharing;
                (left_over, sharing) = (left_over - share, sharing - 1);
                room += share as f32;
            }
            let own = wanted.min(room);
            let shift = match align {
                None | Some(Align::Left) => 0.,
                Some(Align::Center) => ((room - own) / 2.).trunc(),
                Some(Align::Right) => room - own,
            };
            let y = baseline.map_or((height - tall) / 2, |baseline| line - baseline);
            let place = Place { x: column + gap + shift, y: y as f32, width: own, height: tall as f32 };
            column += gap + room;
            place
        };
        cells.iter().map(place).collect()
    }

    fn draw(&self, cell: &Cell, place: Place, cx: &App) -> AnyElement {
        let at = div().absolute().left(px(place.x)).top(px(place.y)).w(px(place.width)).h(px(place.height)).overflow_hidden();
        match &cell.content {
            Content::NoIcon => at,
            Content::Icon(icon, is_grayed) if self.state.is_enabled => at.child(icon.draw(*is_grayed)),
            Content::Icon(icon, _) => at.child(icon.draw_desaturated()),
            Content::Switch(is_on) => {
                // In too little room its middle is what stays.
                let left = ((place.width - on_off_button::WIDTH) / 2.).trunc();
                let switch = OnOffButton::shown(*is_on).enabled(self.state.is_enabled);
                at.child(div().absolute().top_0().left(px(left)).child(switch))
            }
            Content::Text { fragment, font, matches } => {
                let mut fragment = fragment.clone();
                if let Some(color) = self.color_for(fragment.color, cx) {
                    fragment.color = color;
                    fragment.wave = fragment.wave.map(|_| WaveColor::OfText);
                }
                // The cell's text has a border at its sides, which this one's lacks.
                let text = ColoredCell::new(place.height).ipad(-TEXT_BORDER, -TEXT_BORDER).append(fragment).highlight_matches(1, matches);
                at.child(if let Some(font) = font { text.font(font.clone()) } else { text })
            }
        }
        .into_any_element()
    }

    /// Draws it across the list's width, without its selection.
    pub fn painter(self) -> CellPainter {
        let row = Rc::new(self);
        Rc::new(move |window, cx| {
            let height = row.height(window, cx).max(crate::current_theme::list::row_height(cx.theme()).into());
            let (left, right) = Self::insets(cx);
            let sizes: Vec<_> = row.cells.iter().map(|cell| (cell.align, cell.gap, Self::size(cell, window, cx))).collect();
            let row = row.clone();
            let content = crate::size_aware(move |area, _, cx: &mut App| {
                let places = Self::places(&sizes, area.width.into(), height as i32);
                let cells = row.cells.iter().zip(places).filter(|(_, place)| place.width > 0.);
                // Where they lie over each other the first is on top, as Swing paints a panel's children.
                let mut cells: Vec<_> = cells.map(|(cell, place)| row.draw(cell, place, cx)).collect();
                cells.reverse();
                div().relative().size_full().overflow_hidden().children(cells).into_any_element()
            });
            div().w_full().h(px(height)).pl(px(left)).pr(px(right)).child(content).into_any_element()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn columns(cells: &[(Option<Align>, f32)], width: f32) -> Vec<(f32, f32)> {
        let cells: Vec<_> =
            cells.iter().enumerate().map(|(index, &(align, own))| (align, if index == 0 { 0. } else { GAP }, (own, 16, None))).collect();
        LcrRow::places(&cells, width, 24).into_iter().map(|place| (place.x, place.width)).collect()
    }

    /// Where a list 300 wide has them, and one 130 wide.
    #[test]
    fn aligned_cells_share_the_room_that_is_left_over_or_missing() {
        let right = [(None, 16.), (None, 80.), (Some(Align::Right), 63.), (None, 16.)];
        assert_eq!(columns(&right, 268.), [(0., 16.), (22., 80.), (183., 63.), (252., 16.)]);
        assert_eq!(columns(&right, 98.), [(0., 16.), (22., 80.), (108., -32.), (82., 16.)]);
        let center = [(None, 25.), (Some(Align::Center), 56.), (None, 29.)];
        assert_eq!(columns(&center, 268.), [(0., 25.), (104., 56.), (239., 29.)]);
        assert_eq!(columns(&center, 98.), [(0., 25.), (31., 32.), (69., 29.)]);
        let both = [(Some(Align::Left), 98.), (Some(Align::Right), 32.)];
        assert_eq!(columns(&both, 268.), [(0., 98.), (236., 32.)]);
        assert_eq!(columns(&both, 98.), [(0., 79.), (85., 13.)]);
        // Without an aligned one they keep their places.
        assert_eq!(columns(&[(None, 82.), (None, 35.)], 98.), [(0., 82.), (88., 35.)]);
    }

    /// A bold text, one in the editor's font at 16 points, a small one and an icon: each cell's height and baseline.
    #[test]
    fn texts_of_several_fonts_are_on_one_line() {
        let cells =
            [(19, Some(14)), (23, Some(18)), (18, Some(13)), (16, None)].map(|(height, baseline)| (None, 0., (10., height, baseline)));
        let tops: Vec<_> = LcrRow::places(&cells, 268., 24).iter().map(|place| place.y).collect();
        assert_eq!(tops, [5., 1., 6., 4.]);
    }
}
