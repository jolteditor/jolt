// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-api/src/com/intellij/ui/tabs/impl/JBTabsImpl.kt.

//! A row of the popup that lists the hidden tabs (`JBTabsImpl.showListPopup`'s renderer): a tab's icon, text and button.

use std::rc::Rc;

use gpui::{AnyElement, App, ClickEvent, Hsla, IntoElement as _, SharedString, Window, div, prelude::*, px};

use crate::ActiveTheme as _;
use crate::badge::AnyIcon;
use crate::colored_text::{CellFont, Fragment, fragments, fragments_width};
use crate::current_theme::editor_tabs;
use crate::list_popup::{CustomRow, ListEntry, ListItem};

/// The panel's `Borders.empty(0, 5)`, its selection's the same, and its content's insets (0, 9, 0, 3).
const PANEL_INSET: f32 = 5.;
const CONTENT_LEFT: f32 = 9.;
const CONTENT_RIGHT: f32 = 3.;
/// `ActionsList.elementIconGap() - 2`.
const GAP: f32 = 4.;
/// Between the text and the button.
const BUTTON_GAP: f32 = 30.;
const HEIGHT: f32 = 26.;
const BUTTON_SIZE: f32 = 16.;

/// Draws a button in its place, hovered with the pointer over the element with the group it gets.
type DrawButton = Rc<dyn Fn(SharedString, &mut App) -> AnyElement>;
type OnPress = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// A tab in the list.
pub struct HiddenTab {
    pub id: SharedString,
    pub text: Vec<Fragment>,
    pub icon: Option<AnyIcon>,
    /// Whether it is the selected tab, whose icon is as clear as ever.
    pub is_selected: bool,
    /// `TabTheme.underlineHeight` and `underlineColor`: the line before the selected tab, if there is one.
    pub mark: Option<(f32, Hsla)>,
    /// `TabInfo.tabColor`.
    pub color: Option<Hsla>,
    /// Whether the row has room for a button, and before the icon rather than at its end (`closeTabButtonOnTheRight`).
    pub has_button_room: bool,
    pub button_at_start: bool,
    pub button: Option<(DrawButton, OnPress)>,
}

impl HiddenTab {
    /// The row at `position` in the list.
    pub fn row(self, position: usize, window: &Window, cx: &App) -> ListEntry {
        let theme = cx.theme();
        let icon_size = self.icon.as_ref().map(|icon| icon.size(window, cx));
        let icon_width = icon_size.map_or(0., |size| size.width);
        let button = if self.has_button_room { BUTTON_SIZE } else { 0. };
        let start = PANEL_INSET + CONTENT_LEFT;
        let icon_x = start + if self.button_at_start { button + GAP } else { 0. };
        let text_x = icon_x + icon_width + GAP;
        let text_end = text_x + fragments_width(&self.text, window, cx).ceil();
        let content_end = if self.button_at_start { text_end } else { text_end + BUTTON_GAP + button };
        let width = content_end + CONTENT_RIGHT + PANEL_INSET;
        let metrics = CellFont::label(theme.ui_font_size, cx).metrics(gpui::FontWeight::NORMAL, cx);
        // `BoxLayout`: the middles of the icons and the text (`SimpleColoredComponent` without borders) are on a line that parts the
        // row as it parts the highest of them, whose middle is rounded.
        let icon_height = icon_size.map_or(BUTTON_SIZE, |size| size.height) as i32;
        let (icon_middle, text_middle) = (icon_height.max(BUTTON_SIZE as i32) / 2, metrics.height / 2);
        let (above, below) = (icon_middle.max(text_middle), icon_middle.max(metrics.height - text_middle));
        let middle = HEIGHT as i32 * above / (above + below);
        let (icon_top, component_top) = (px((middle - icon_middle) as f32), middle - text_middle);
        let text_top = metrics.top_for_baseline(component_top + metrics.colored_component_baseline(metrics.height));
        let line_height = metrics.line_height();
        let opacity = if self.is_selected { 1. } else { editor_tabs::unselected_alpha(theme) };
        let text: String = self.text.iter().map(|fragment| fragment.text.as_ref()).collect();
        let (icon, pieces, at_start) = (self.icon, self.text, self.button_at_start);
        let mark = self.mark.filter(|(width, _)| self.is_selected && *width > 0.);
        let button = self.button;
        let render = move |_: bool, window: &mut Window, cx: &mut App| {
            let group = SharedString::from(format!("hidden-tab-button-{position}"));
            let button = button.as_ref().map(|(draw, press)| {
                let press = press.clone();
                let place = div().id(("hidden-tab-button", position)).group(group.clone()).absolute().top(icon_top);
                let place = if at_start { place.left(px(start)) } else { place.right(px(PANEL_INSET + CONTENT_RIGHT)) };
                place.child(draw(group.clone(), cx)).on_click(move |event, window, cx| {
                    cx.stop_propagation();
                    press(event, window, cx);
                })
            });
            let icon = icon.as_ref().map(|icon| div().absolute().left(px(icon_x)).top(icon_top).opacity(opacity).child(icon.draw(false)));
            // The text's component is no higher than its line, which cuts off the end of a wave under it.
            let name = div().absolute().left_0().top(text_top - px(component_top as f32)).h(line_height).line_height(line_height);
            let name = name.child(fragments(pieces.iter().cloned(), window, cx));
            let component = div().absolute().left(px(text_x)).top(px(component_top as f32)).w(px(text_end - text_x));
            let name = component.h(px(metrics.height as f32)).overflow_hidden().child(name);
            let mark = mark.map(|(width, color)| {
                let place = div().absolute().left(px(PANEL_INSET)).top(px(2.)).w(px(width)).h(px(HEIGHT - 4.));
                place.rounded(px(2.)).bg(color)
            });
            div().relative().size_full().children(mark).children(icon).child(name).children(button).into_any_element()
        };
        ListEntry::Item(ListItem {
            custom: Some(CustomRow {
                height: HEIGHT,
                width,
                selection: None,
                inset: Some(PANEL_INSET),
                background: self.color,
                render: Rc::new(render),
            }),
            ..ListItem::new(self.id, text)
        })
    }
}
