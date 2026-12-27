//! The active theme.

use std::rc::Rc;

use gpui::{App, AppContext as _, IntoElement as _, ParentElement as _, Styled as _, Window, div, px};
use jolt_theme::{Color, Value};
use jolt_ui::colored_text::{ColoredCell, Fragment};
use jolt_ui::shadow::Shadow;
use jolt_ui::table::{Table, TableColumn};
use jolt_ui::{ActiveTheme as _, current_theme, hsla, tree};

use crate::gallery::Content;
use crate::specimen::{section, still};

/// A swatch's size.
const SWATCH: f32 = 14.;
const SWATCH_LEFT: f32 = 4.;

pub fn colors(_: &mut Window, cx: &mut App) -> Content {
    let mut keys: Vec<(String, Color)> = cx
        .theme()
        .defaults()
        .iter()
        .filter_map(|(key, value)| if let Value::Color(color) = value { Some((key.to_owned(), *color)) } else { None })
        .collect();
    keys.sort_by(|(a, _), (b, _)| a.cmp(b));
    let keys = Rc::new(keys);
    let columns = vec![TableColumn::new("Key", 360.), TableColumn::new("Color", 120.)];
    let count = keys.len();
    let table = cx.new(|cx| {
        let shown = keys.clone();
        let render = move |row: usize, column: usize, state: jolt_ui::table::CellState, _: &mut Window, cx: &mut App| {
            let (key, color) = &shown[row];
            let height = Table::row_height(cx);
            if column == 0 {
                let cell = ColoredCell::new(height).append(Fragment::new(key.clone(), state.foreground));
                return tree::paint_element(jolt_ui::speed_search::highlight(cell, 1, state.speed_search.as_deref()));
            }
            let (color, line) = (*color, current_theme::window::separator(cx.theme()));
            let cell = ColoredCell::new(height).append(Fragment::new(format!("#{}", color.to_hex(color.a != 0xFF)), state.foreground));
            Rc::new(move |_: &mut Window, _: &mut App| {
                let swatch = div().flex_none().w(px(SWATCH)).h(px(SWATCH)).rounded(px(3.)).border_1().border_color(line).bg(hsla(color));
                div().flex().items_center().h(px(height)).pl(px(SWATCH_LEFT)).child(swatch).child(cell.clone()).into_any_element()
            })
        };
        let mut table = Table::new(columns, render, cx);
        let text = |(key, color): &(String, Color), column: usize| {
            if column == 0 { key.clone() } else { format!("#{}", color.to_hex(color.a != 0xFF)) }
        };
        let (searched, measured, copied) = (keys.clone(), keys.clone(), keys.clone());
        table.set_cell_text(move |row, column, _| text(&copied[row], column));
        table.set_cell_width(move |row, column, window, cx| {
            let cell = ColoredCell::new(Table::row_height(cx))
                .append(Fragment::new(text(&measured[row], column), current_theme::table::foreground(cx.theme())));
            cell.preferred_width(window, cx) + if column == 0 { 0. } else { SWATCH_LEFT + SWATCH }
        });
        table.set_search_text(move |row, _| Some(searched[row].0.clone()));
        table.set_row_count(count, cx);
        table
    });
    Content::new(move |_, cx| {
        let theme = cx.theme();
        let line = current_theme::window::separator(theme);
        let common = [
            ("Window", current_theme::window::background(theme)),
            ("Text", current_theme::window::foreground(theme)),
            ("Secondary text", current_theme::window::info_foreground(theme)),
            ("Disabled text", current_theme::window::disabled_foreground(theme)),
            ("Separator", line),
            ("Tool window", current_theme::tool_window::background(theme)),
            ("Editor", current_theme::editor::background(theme)),
            ("Selection", current_theme::tree::selection_background(theme, true)),
            ("Selection without focus", current_theme::tree::selection_background(theme, false)),
            ("Hover", current_theme::tree::hover_background(theme)),
        ];
        let swatch = |color| div().w(px(96.)).h(px(48.)).rounded(px(6.)).border_1().border_color(line).bg(color);
        let common = common.map(|(name, color)| still(name, swatch(color)));
        vec![
            section("Common colors", common.into()),
            section("Colors of the theme", vec![still("Keys", div().w(px(520.)).h(px(420.)).child(table.clone()))]).note(format!(
                "The {count} color keys that the theme sets or inherits. Click the table and type a part of a key to find it."
            )),
        ]
    })
}

pub fn shadows(_: &mut Window, _: &mut App) -> Content {
    Content::new(|_, cx| {
        let theme = cx.theme();
        let background = theme.color_or("Popup.background", 0x2B2D30);
        let shadow = |name: &'static str, shadow: Shadow| {
            let (width, height, insets) = (180., 110., shadow.insets(theme));
            let (left, top) = (insets.left as f32, insets.top as f32);
            let content = div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(width - left - insets.right as f32))
                .h(px(height - top - insets.bottom as f32))
                .bg(background);
            still(name, div().relative().w(px(width)).h(px(height)).children(shadow.paint(width, height, 0., None, theme)).child(content))
        };
        vec![section("Shadows", vec![shadow("Dialogs in the frame", Shadow::Ide), shadow("Notifications", Shadow::Notification)])]
    })
}
