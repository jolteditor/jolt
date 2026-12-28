//! Drawing a GUI Designer form laid out by [`crate::grid_layout_manager`]: its components'
//! sizes as Swing gives them, and each element placed at the bounds the layout gives it.

use gpui::{AnyElement, App, Entity, IntoElement, ParentElement, SharedString, Styled, Window, div, px};

use crate::combo_box::ComboBox;
pub use crate::grid_layout_manager::Rectangle;
use crate::grid_layout_manager::{GridConstraints as C, GridLayoutManager, Item, Layout};
use crate::text_metrics::java_string_width;
use crate::{ActiveTheme, FontMetrics, Insets, Size};

/// A `JLabel`'s size: its text's width and the font's height.
pub fn label_size(text: &str, window: &Window, cx: &App) -> Size {
    let theme = cx.theme();
    let font = crate::fonts::ui_font(&theme.ui_font_family);
    let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
    let text = crate::mnemonic::without_marker(text);
    Size::new(f32::from(java_string_width(&text, &font, theme.ui_font_size, window)) as i32, metrics.height)
}

/// A form's label in the first column: its own size, fixed, at `anchor`.
pub fn label_item(row: usize, anchor: i32, text: &str, window: &Window, cx: &App) -> Item {
    let size = label_size(text, window, cx);
    Item::new(C::new(row, 0, 1, 1, anchor, C::FILL_NONE, C::SIZEPOLICY_FIXED, C::SIZEPOLICY_FIXED), size, size)
}

/// A check box or radio button of a form, at the left of its cell.
pub fn check_box_item(row: usize, text: &str, window: &Window, cx: &App) -> Item {
    let size = Size::new(crate::checkbox::CheckBox::width(text, window, cx) as i32, crate::checkbox::HEIGHT as i32);
    let shrinks_and_grows = C::SIZEPOLICY_CAN_SHRINK | C::SIZEPOLICY_CAN_GROW;
    Item::new(C::new(row, 0, 1, 1, C::ANCHOR_WEST, C::FILL_NONE, shrinks_and_grows, C::SIZEPOLICY_FIXED), size, size)
}

/// The form's root panel: its grid, without a margin, and the components in it.
pub struct GridForm {
    grid: GridLayoutManager,
    items: Vec<Item>,
}

impl GridForm {
    pub fn new(rows: usize, columns: usize, items: Vec<Item>) -> Self {
        Self { grid: GridLayoutManager::with_margin_and_gaps(rows, columns, Insets::all(0), -1, -1), items }
    }

    /// With a margin around the grid.
    pub fn with_margin(mut self, margin: Insets) -> Self {
        self.grid.margin = margin;
        self
    }

    pub fn preferred_size(&self) -> gpui::Size<f32> {
        let size = self.grid.preferred_size(&self.items, Insets::all(0));
        gpui::size(size.width as f32, size.height as f32)
    }

    /// `minimumLayoutSize`, which a dialog around the form can't shrink below.
    pub fn minimum_size(&self) -> gpui::Size<f32> {
        let size = self.grid.minimum_size(&self.items, Insets::all(0));
        gpui::size(size.width as f32, size.height as f32)
    }

    /// The form laid out in its panel's bounds, `area` (`layoutContainer`).
    pub fn layout(&self, area: gpui::Size<f32>) -> Layout {
        self.grid.layout(&self.items, Insets::all(0), Size::new(area.width as i32, area.height as i32))
    }
}

/// An item's bounds in the layout, `None` for one not placed.
pub fn bounds(layout: &Layout, index: usize) -> Option<Rectangle> {
    layout.bounds.get(index).copied().flatten()
}

/// The bounds of an item of a nested grid, in the form: the nested panel's bounds offset by the
/// item's in the panel.
pub fn nested_bounds(layout: &Layout, panel: usize, index: usize) -> Option<Rectangle> {
    let origin = bounds(layout, panel)?;
    let inner = layout.nested.get(panel)?.as_ref()?.bounds.get(index).copied().flatten()?;
    Some(Rectangle { x: inner.x + origin.x, y: inner.y + origin.y, ..inner })
}

/// An element at a layout's bounds.
pub fn place(bounds: Option<Rectangle>, element: impl IntoElement) -> Option<AnyElement> {
    let bounds = bounds?;
    Some(
        div()
            .absolute()
            .left(px(bounds.x as f32))
            .top(px(bounds.y as f32))
            .w(px(bounds.width as f32))
            .h(px(bounds.height as f32))
            .child(element)
            .into_any_element(),
    )
}

/// The same with a tooltip text of the component's (`setToolTipText`).
pub fn place_tipped(
    bounds: Option<Rectangle>,
    id: &'static str,
    tooltip: impl Into<SharedString>,
    element: impl IntoElement,
) -> Option<AnyElement> {
    let size = bounds?;
    let element = div().w(px(size.width as f32)).h(px(size.height as f32)).child(element);
    place(bounds, crate::help_tooltip::tipped(id, tooltip, element))
}

/// A `JLabel`'s text at its bounds, centered in them as Swing lays a label out.
pub fn label(text: impl Into<SharedString>, bounds: Option<Rectangle>, cx: &App) -> Option<AnyElement> {
    colored_label(text, bounds, cx.theme().color_or("Label.foreground", 0xD1D3D9), cx)
}

/// The same with the text in `color`.
pub fn colored_label(text: impl Into<SharedString>, bounds: Option<Rectangle>, color: gpui::Hsla, cx: &App) -> Option<AnyElement> {
    place(bounds, label_box(text, bounds?.height, color, cx))
}

/// A `JLabel` with a tooltip text.
pub fn label_tipped(
    text: impl Into<SharedString>,
    bounds: Option<Rectangle>,
    id: &'static str,
    tooltip: impl Into<SharedString>,
    cx: &App,
) -> Option<AnyElement> {
    let color = cx.theme().color_or("Label.foreground", 0xD1D3D9);
    place_tipped(bounds, id, tooltip, label_box(text, bounds?.height, color, cx))
}

/// A label's text in a box that is `height` tall, as it is: an `&` marks no mnemonic in it.
pub(crate) fn plain_label_box(text: SharedString, height: i32, color: gpui::Hsla, cx: &App) -> gpui::Div {
    let theme = cx.theme();
    let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
    div().relative().size_full().child(
        div()
            .absolute()
            .left_0()
            .top(metrics.top_for_baseline(metrics.label_baseline(0, height)))
            .font(crate::fonts::ui_font(&theme.ui_font_family))
            .text_size(theme.ui_font_size)
            .line_height(metrics.line_height())
            .whitespace_nowrap()
            .text_color(color)
            .child(text),
    )
}

/// A label's text, which may have a mnemonic in it, in a box that is `height` tall.
fn label_box(text: impl Into<SharedString>, height: i32, color: gpui::Hsla, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
    let baseline = metrics.label_baseline(0, height);
    let (text, mnemonic) = crate::mnemonic::split(text.into());
    let label = plain_label_box(text.clone(), height, color, cx);
    match mnemonic {
        Some(index) => {
            let place_of_text = (0., baseline as f32);
            crate::mnemonic::LetterLabel { label, text, index, place: Some(place_of_text), color, is_enabled: true }.into_any_element()
        }
        None => label.into_any_element(),
    }
}

/// A combo box at a layout's bounds, as wide as they are.
pub fn place_combo(bounds: Option<Rectangle>, combo: &Entity<ComboBox>, cx: &mut App) -> Option<AnyElement> {
    combo.update(cx, |combo, _| combo.lay_out(bounds.map_or(0., |bounds| bounds.width as f32)));
    place(bounds, combo.clone())
}

/// The same with a tooltip text.
pub fn place_combo_tipped(
    bounds: Option<Rectangle>,
    id: &'static str,
    tooltip: impl Into<SharedString>,
    combo: &Entity<ComboBox>,
    cx: &mut App,
) -> Option<AnyElement> {
    combo.update(cx, |combo, _| combo.lay_out(bounds.map_or(0., |bounds| bounds.width as f32)));
    place_tipped(bounds, id, tooltip, combo.clone())
}
