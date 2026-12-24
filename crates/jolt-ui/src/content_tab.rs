// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/content/ContentTabLabel.java
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/content/ContentLabel.java
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/content/AdditionalIcon.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/content/BaseLabel.java
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/content/TabContentLayout.java (paintComponent)

//! A content tab in a tool window header (`ContentTabLabel`): the content's name between the
//! header tab insets, over the Islands tab pill that `TabContentLayout.paintComponent` paints for
//! it, and the button that closes or unpins the tab.

use gpui::{App, ClickEvent, ElementId, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled, Window, div, prelude::*, px};

use crate::current_theme::tool_window;
use crate::help_tooltip::HelpTooltip;
use crate::popup_menu::{ActionShortcuts, ActionTexts};
use crate::{ActiveTheme as _, islands_tab};

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// `ContentLabel.ICONS_GAP`, and the 4 pixels its icons after the text go into the right inset.
const ICONS_GAP: f32 = 3.;
const ICONS_INTO_INSET: f32 = 4.;
const ICON_SIZE: f32 = 16.;
/// `ContentTabLabel.MAX_WIDTH`.
const MAX_WIDTH: f32 = 400.;

#[derive(IntoElement)]
pub struct ContentTab {
    id: ElementId,
    title: SharedString,
    counter: Option<SharedString>,
    /// The title is an HTML table with a cell for the counter, which may be empty.
    table: bool,
    selected: bool,
    active: bool,
    multiple: bool,
    pinned: bool,
    on_close: Option<ClickHandler>,
    on_click: Option<ClickHandler>,
}

/// The width of the cell between the title and the number.
const COUNTER_GAP: gpui::Pixels = px(8.);
/// Around a title with a counter, an HTML table: `LafCssProvider`'s `table { border: none }`, which
/// Swing lays out as a border this wide.
const TABLE_BORDER: f32 = 2.;

impl ContentTab {
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            counter: None,
            table: false,
            selected: false,
            active: false,
            multiple: false,
            pinned: false,
            on_close: None,
            on_click: None,
        }
    }

    /// A number after the title in the inactive text color (`ProblemsViewPanel.getName`).
    pub fn counter(mut self, count: usize) -> Self {
        self.counter = (count > 0).then(|| count.to_string().into());
        self.table = true;
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Whether the tool window is active, which paints the selected tab's pill as focused.
    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    /// Whether the tool window holds more than one content, which colors the selected tab's text
    /// as an underlined tab's (`getActiveFg`, `getPassiveFg`).
    pub fn multiple(mut self, multiple: bool) -> Self {
        self.multiple = multiple;
        self
    }

    /// Gives the tab its button (`CloseContentTabAction`): it closes the tab, or unpins a pinned
    /// one.
    pub fn closeable(mut self, pinned: bool, on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.pinned = pinned;
        self.on_close = Some(Box::new(on_close));
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for ContentTab {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let height = tool_window::header_height(theme);
        let insets = tool_window::tab_insets(theme);
        let group = SharedString::from(format!("content-tab-{}", self.title));
        let foreground = if self.multiple && self.selected {
            tool_window::underlined_tab_foreground(theme, self.active)
        } else {
            tool_window::header_tab_foreground(theme)
        };
        // `updateText`: the text cut to the greatest width, a tooltip showing it whole.
        let icons = if self.on_close.is_some() { ICON_SIZE + ICONS_GAP } else { 0. };
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let available = MAX_WIDTH - icons - f32::from(insets.left + insets.right);
        let title: SharedString =
            crate::text_metrics::clip_string(&self.title, available, &font, tool_window::header_font_size(theme), window).into();
        let cut = title != self.title;
        let close = self.on_close.map(|on_close| {
            // The icon after the text, from 4 pixels into the right inset; a pixel under the middle
            // (`AdditionalIcon.getIconY`). Its click area is as tall as the tab.
            let (icon, hovered_icon) = if self.pinned {
                ("expui/general/pin.svg", "expui/general/pin.svg")
            } else {
                ("expui/general/closeSmall.svg", "expui/general/closeSmallHovered.svg")
            };
            let message = |key| ActionTexts::message("messages.IdeBundle", key, &[], cx).unwrap_or_default();
            // `getTooltip`: the shortcut for the selected tab only.
            let tooltip = if self.pinned {
                message("action.unpin.tab.tooltip")
            } else {
                match ActionShortcuts::text("CloseActiveTab", cx).filter(|_| self.selected) {
                    Some(shortcut) => format!("{} ({shortcut})", message("tooltip.close.tab")).into(),
                    None => message("tooltip.close.tab"),
                }
            };
            let hover = SharedString::from(format!("{group}-close"));
            let top = px(((f32::from(height) - ICON_SIZE) / 2.).floor() + 1.);
            let button = div()
                .id("close")
                .group(hover.clone())
                .absolute()
                .top_0()
                .right(px(ICONS_GAP + ICONS_INTO_INSET))
                .w(px(ICON_SIZE))
                .h(height)
                .child(div().absolute().left_0().top(top).group_hover(hover.clone(), |d| d.invisible()).child(crate::icon(icon)))
                .child(div().absolute().left_0().top(top).invisible().group_hover(hover, |d| d.visible()).child(crate::icon(hovered_icon)))
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |event, window, cx| {
                    cx.stop_propagation();
                    on_close(event, window, cx);
                });
            HelpTooltip::new(tooltip).wrap(button, "close-help")
        });
        let border = if self.table { TABLE_BORDER } else { 0. };
        let tab = div()
            .id(self.id)
            .group(group.clone())
            .relative()
            .flex_none()
            .h(height)
            .text_size(tool_window::header_font_size(theme))
            .flex()
            .items_center()
            .pl(insets.left + px(border))
            .pr(insets.right + px(icons + border))
            .child(islands_tab::pill(height, false, self.active, self.selected, None, group, theme))
            .child(div().relative().whitespace_nowrap().text_color(foreground).child(title))
            .children(self.counter.map(|counter| {
                let color = crate::current_theme::window::info_foreground(theme);
                div().relative().pl(COUNTER_GAP).whitespace_nowrap().text_color(color).child(counter)
            }))
            .children(close)
            .when_some(self.on_click, |d, handler| d.on_click(handler));
        if cut { HelpTooltip::new(self.title).wrap(tab, "content-tab-help").into_any_element() } else { tab.into_any_element() }
    }
}
