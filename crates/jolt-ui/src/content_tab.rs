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

use gpui::{
    App, ClickEvent, ElementId, IntoElement, MouseUpEvent, ParentElement as _, Pixels, RenderOnce, SharedString, Styled, Window, div,
    prelude::*, px,
};

use crate::current_theme::tool_window;
use crate::help_tooltip::HelpTooltip;
use crate::list_popup::CustomRow;
use crate::popup_menu::{ActionShortcuts, ActionTexts};
use crate::press::Releases;
use crate::{ActiveTheme as _, islands_tab};

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
type BoundsHandler = Box<dyn Fn(gpui::Bounds<gpui::Pixels>, &mut Window, &mut App)>;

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
    /// The tab stands for several contents (`TabbedContentTabLabel`), of which a click shows the list.
    has_choices: bool,
    simplified: bool,
    on_close: Option<ClickHandler>,
    on_click: Option<ClickHandler>,
    on_click_bounds: Option<BoundsHandler>,
    close_clicks: Option<Releases>,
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
            has_choices: false,
            simplified: false,
            on_close: None,
            on_click: None,
            on_click_bounds: None,
            close_clicks: None,
        }
    }

    /// A number after the title in the inactive text color (`ProblemsViewPanel.getName`).
    pub fn counter(mut self, count: usize) -> Self {
        self.counter = counter_text(count);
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

    /// Draws only its text and buttons (`Content.SIMPLIFIED_TAB_RENDERING_KEY`, for a tool window's only tab).
    pub fn simplified(mut self, simplified: bool) -> Self {
        self.simplified = simplified;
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

    /// Has an arrow tell that the tab has a list of contents to choose from (`SelectContentTabAction`).
    pub fn choices(mut self, has_choices: bool) -> Self {
        self.has_choices = has_choices;
        self
    }

    /// A click which wants to know where the tab is, to show something under it.
    pub fn on_click_bounds(mut self, handler: impl Fn(gpui::Bounds<gpui::Pixels>, &mut Window, &mut App) + 'static) -> Self {
        self.on_click_bounds = Some(Box::new(handler));
        self
    }

    /// What a middle or Shift-click on the tab does (`ToolWindowContentUi.processHide`), after its own click.
    pub fn on_close_click(mut self, handler: impl Fn(&MouseUpEvent, &mut Window, &mut App) + 'static) -> Self {
        self.close_clicks = Some(Releases::closing((self.id.clone(), "close-clicks"), handler));
        self
    }
}

/// How wide a text is in an HTML table's cell.
fn cell_width(text: &str, size: Pixels, window: &Window, theme: &crate::Theme) -> Pixels {
    px(crate::text_metrics::java_text_width(text, &crate::fonts::ui_font(&theme.ui_font_family), size, window).ceil())
}

/// A title, with its counter if it is an HTML table. Its parts are whole points wide, as the label's preferred size is.
fn titled(
    title: SharedString,
    table: bool,
    counter: Option<SharedString>,
    foreground: gpui::Hsla,
    size: Pixels,
    window: &Window,
    theme: &crate::Theme,
) -> gpui::Div {
    let font = crate::fonts::ui_font(&theme.ui_font_family);
    let title_width =
        if table { cell_width(&title, size, window, theme) } else { crate::text_metrics::java_string_width(&title, &font, size, window) };
    div()
        .flex()
        .flex_none()
        .whitespace_nowrap()
        .when(table, |title| title.px(px(TABLE_BORDER)))
        .child(div().flex_none().w(title_width).text_color(foreground).child(title))
        .children(counter.map(|counter| {
            let color = crate::current_theme::window::info_foreground(theme);
            let width = COUNTER_GAP + cell_width(&counter, size, window, theme);
            div().flex_none().w(width).pl(COUNTER_GAP).text_color(color).child(counter)
        }))
}

/// The number after a title, none for 0.
fn counter_text(count: usize) -> Option<SharedString> {
    (count > 0).then(|| count.to_string().into())
}

/// The row of a tab with a counter in a list of tabs, a label with the same HTML.
pub fn counted_row(title: SharedString, count: usize, window: &Window, cx: &App) -> CustomRow {
    let theme = cx.theme();
    let height = f32::from(crate::current_theme::list::row_height(theme));
    let left = f32::from(crate::popup_window::content_left(theme));
    let width_of = |text: &str| f32::from(cell_width(text, theme.ui_font_size, window, theme));
    let counter = counter_text(count);
    let number = counter.as_ref().map_or(0., |counter| f32::from(COUNTER_GAP) + width_of(counter));
    let width = 2. * (left + TABLE_BORDER) + width_of(&title) + number;
    let render = move |selected: bool, window: &mut Window, cx: &mut App| {
        let theme = cx.theme();
        let metrics = crate::FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let foreground = theme.color_or(if selected { "List.selectionForeground" } else { "List.foreground" }, 0xD1D3D9);
        titled(title.clone(), true, counter.clone(), foreground, theme.ui_font_size, window, theme)
            .absolute()
            .left(px(left))
            .top(metrics.top_for_baseline(metrics.label_baseline(0, height as i32)))
            .line_height(metrics.line_height())
            .into_any_element()
    };
    CustomRow { height, width, selection: None, inset: None, background: None, render: std::rc::Rc::new(render) }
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
        let icon_count = [self.has_choices, self.on_close.is_some()].into_iter().filter(|shows| *shows).count();
        let icons = icon_count as f32 * (ICON_SIZE + ICONS_GAP);
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let available = MAX_WIDTH - icons - f32::from(insets.left + insets.right);
        let title: SharedString =
            crate::text_metrics::clip_string(&self.title, available, &font, tool_window::header_font_size(theme), window).into();
        let cut = title != self.title;
        // The icons after the text, from 4 pixels into the right inset; a pixel under the middle
        // (`AdditionalIcon.getIconY`).
        let icon_top = px(((f32::from(height) - ICON_SIZE) / 2.).floor() + 1.);
        let last_icon_right = ICONS_GAP + ICONS_INTO_INSET;
        // `JBUI.CurrentTheme.ToolWindow.comboTabIcon`. A click on it is one on the tab.
        let arrow = self.has_choices.then(|| {
            let right = last_icon_right + if self.on_close.is_some() { ICON_SIZE + ICONS_GAP } else { 0. };
            div().absolute().right(px(right)).top(icon_top).child(crate::icon("expui/general/chevronDown.svg"))
        });
        let close = self.on_close.map(|on_close| {
            // Its click area is as tall as the tab.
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
            let button = div()
                .id("close")
                .group(hover.clone())
                .absolute()
                .top_0()
                .right(px(last_icon_right))
                .w(px(ICON_SIZE))
                .h(height)
                .child(div().absolute().left_0().top(icon_top).group_hover(hover.clone(), |d| d.invisible()).child(crate::icon(icon)))
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .top(icon_top)
                        .invisible()
                        .group_hover(hover, |d| d.visible())
                        .child(crate::icon(hovered_icon)),
                )
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |event, window, cx| {
                    cx.stop_propagation();
                    on_close(event, window, cx);
                });
            HelpTooltip::new(tooltip).wrap(button, "close-help")
        });
        let tab = div()
            .id(self.id)
            .group(group.clone())
            .relative()
            .flex_none()
            .h(height)
            .text_size(tool_window::header_font_size(theme))
            .flex()
            .items_center()
            .pl(insets.left)
            .pr(insets.right + px(icons))
            .when(!self.simplified, |tab| tab.child(islands_tab::pill(height, false, self.active, self.selected, None, group, theme)))
            .child(titled(title, self.table, self.counter, foreground, tool_window::header_font_size(theme), window, theme).relative())
            .children(arrow)
            .children(close)
            .children(self.close_clicks)
            .when_some(self.on_click, |d, handler| d.on_click(handler))
            .when_some(self.on_click_bounds, |tab, handler| {
                let bounds = std::rc::Rc::new(std::cell::Cell::new(gpui::Bounds::default()));
                let drawn = bounds.clone();
                tab.child(gpui::canvas(move |area, _, _| drawn.set(area), |_, _, _, _| {}).absolute().inset_0())
                    .on_click(move |_, window, cx| handler(bounds.get(), window, cx))
            });
        if cut { HelpTooltip::new(self.title).wrap(tab, "content-tab-help").into_any_element() } else { tab.into_any_element() }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{Context, Modifiers, MouseButton, Render, TestAppContext, point};

    use super::*;

    type Log = Rc<RefCell<Vec<&'static str>>>;

    struct Tabs(Log);

    impl Render for Tabs {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let says = |text: &'static str| {
                let log = self.0.clone();
                move || log.borrow_mut().push(text)
            };
            let (click, button, close) = (says("select"), says("button"), says("close"));
            let tab = ContentTab::new("tab", "A tab with a name")
                .closeable(false, move |_, _, _| button())
                .on_click(move |_, _, _| click())
                .on_close_click(move |_, _, _| close());
            div().size_full().flex().items_start().child(tab)
        }
    }

    /// `ContentTabLabel` with `ToolWindowContentUi`'s listener: the close click comes with the release, after the tab's own.
    #[gpui::test]
    fn clicks_on_a_tab(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let log = Log::default();
        let (_, mut cx) = cx.add_window_view(|_, _| Tabs(log.clone()));
        let cx = &mut cx;
        let (inside, outside) = (point(px(20.), px(20.)), point(px(20.), px(300.)));
        let taken = || std::mem::take(&mut *log.borrow_mut());
        cx.simulate_click(inside, Modifiers::none());
        assert_eq!(taken(), ["select"]);
        cx.simulate_click(inside, Modifiers::shift());
        assert_eq!(taken(), ["select", "close"]);
        cx.simulate_mouse_down(inside, MouseButton::Middle, Modifiers::none());
        assert!(taken().is_empty(), "it waits for the release");
        cx.simulate_mouse_up(outside, MouseButton::Middle, Modifiers::none());
        assert_eq!(taken(), ["close"], "wherever that is");
        cx.simulate_mouse_down(outside, MouseButton::Middle, Modifiers::none());
        cx.simulate_mouse_up(inside, MouseButton::Middle, Modifiers::none());
        cx.simulate_mouse_down(inside, MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_up(inside, MouseButton::Right, Modifiers::none());
        assert!(taken().is_empty());
        // Shift counts as it is when the button is let go.
        cx.simulate_mouse_down(inside, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(outside, MouseButton::Left, Modifiers::shift());
        assert_eq!(taken(), ["close"]);
    }
}
