// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/EditorBasedStatusBarPopup.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/PositionPanel.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/ToggleReadOnlyAttributePanel.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/IdeStatusBarImpl.kt (size and borders)
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/TextPanel.kt (text widgets)
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/WidgetEffectRenderer.kt (hover)
// - platform/lang-impl/src/com/intellij/psi/codeStyle/statusbar/CodeStyleStatusBarPanel.java (the indent)
// - platform/util/ui/src/com/intellij/util/ui/JBUI.java (CurrentTheme.StatusBar)

//! The status bar: the navigation bar on the left, text widgets on the right.

mod widget_drag;
mod widget_order;

use std::collections::HashMap;

use gpui::{
    App, AppContext as _, Bounds, Context, Div, Entity, FocusHandle, FontWeight, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Pixels, SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder as _, px,
};
use jolt_ui::current_theme::status_bar;
use jolt_ui::help_tooltip::HelpTooltip;
use jolt_ui::{ActiveTheme, FontMetrics, Insets, Theme, icon};

pub(crate) use widget_order::WidgetOrder;

use crate::bar_focus::{BarFocus, PassesTo, Stop};
use crate::editor_area::EditorArea;

const ICON: i32 = 16;
/// `minIconHeight`: 18 + 1 + 1.
const MIN_ICON_HEIGHT: i32 = 20;
/// `JBUI.Borders.empty(0, 10)` around the status bar's content.
const HORIZONTAL_PADDING: f32 = 10.;
/// `CodeStyleStatusBarPanel`'s strut, between its icon and its text.
const INDENT_STRUT: f32 = 4.;
/// The corner arc of a hovered widget (`WidgetEffectRenderer.paintHover`).
const HOVER_ARC: f32 = 4.;
/// The group of a widget and its hover background.
const HOVERED_WIDGET: &str = "status-widget";

#[derive(Clone)]
pub(crate) enum Widget {
    Position(SharedString),
    /// The line separators, and whether they can change.
    Endings(&'static str, bool),
    Encoding(crate::editor_area::encodings::EncodingState),
    Indent(crate::editor_area::indents::IndentState),
    ReadOnly(bool),
    LanguageServices(crate::language_service_widget::StatusIcon),
    /// The editor selects columns (`ColumnSelectionModePanel`).
    ColumnMode,
}

impl Widget {
    /// The id of its factory (`StatusBarWidgetFactory.getId`), which its toggle has.
    fn factory(&self) -> &'static str {
        match self {
            Self::Position(_) => "Position",
            Self::Endings(..) => "LineSeparator",
            Self::Encoding(_) => "Encoding",
            Self::Indent(_) => "CodeStyleStatusBarWidget",
            Self::ReadOnly(_) => "ReadOnlyAttribute",
            Self::LanguageServices(_) => "LanguageServiceStatusBarWidget",
            Self::ColumnMode => crate::workbench::COLUMN_MODE,
        }
    }
}

/// `IdeStatusBarImpl.getPreferredSize`: the top border, then the larger of the icon height and
/// `TextPanel.computeTextHeight()` with the widget insets.
pub(crate) fn height(cx: &App) -> f32 {
    let (_, metrics) = font(cx);
    (cx.theme().int("StatusBar.topBorderWidth", 1) + content_height(&metrics, cx.theme())) as f32
}

/// `JBUI.CurrentTheme.StatusBar.Widget.border()` in the New UI.
pub(crate) fn widget_insets(theme: &Theme) -> Insets {
    theme.defaults().insets("StatusBar.Widget.widgetInsets").unwrap_or(Insets::new(6, 8, 6, 8))
}

/// `WidgetEffectRenderer.calcHoverInsetsCorrection`: how far the hover background is from a widget's
/// edges: the widget's own insets less `StatusBar.Widget.hoverInsets`, which it reaches past the
/// widget's content.
pub(crate) fn hover_insets(theme: &Theme) -> Insets {
    let hover = theme.defaults().insets("StatusBar.Widget.hoverInsets").unwrap_or(Insets::new(3, 4, 1, 4));
    let own = widget_insets(theme);
    let correct = |own: i32, hover: i32| (own - hover).max(0);
    Insets::new(
        correct(own.top, hover.top),
        correct(own.left, hover.left),
        correct(own.bottom, hover.bottom),
        correct(own.right, hover.right),
    )
}

pub(crate) fn font(cx: &App) -> (gpui::Pixels, FontMetrics) {
    let theme = cx.theme();
    let size = theme.ui_font_size + px(theme.int("StatusBar.fontSizeOffset", 0) as f32);
    (size, FontMetrics::new(&theme.ui_font_family, size, FontWeight::NORMAL, cx))
}

fn content_height(metrics: &FontMetrics, theme: &Theme) -> i32 {
    let insets = widget_insets(theme);
    MIN_ICON_HEIGHT.max(metrics.height + insets.top + insets.bottom)
}

/// What a click on a widget does, given where the widget is.
#[derive(Clone)]
struct Click {
    run: std::rc::Rc<dyn Fn(Bounds<Pixels>, &mut Window, &mut App)>,
    /// It opens a popup, which another click only closes.
    opens_popup: bool,
}

/// What a frame's status bar keeps between its drawings (`IdeStatusBarImpl`).
pub(crate) struct StatusBar {
    /// Where its widgets are, by their factories.
    bounds: std::rc::Rc<std::cell::RefCell<HashMap<&'static str, Bounds<Pixels>>>>,
    /// The widgets it shows, in their order.
    widgets: Vec<Widget>,
    order: WidgetOrder,
    /// The focus in it, the navigation bar included.
    pub focus: Entity<BarFocus>,
    press: Option<widget_drag::Press>,
    drag: Option<widget_drag::Drag>,
}

impl StatusBar {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let focus = cx.new(|cx| BarFocus::new(PassesTo::Next, cx));
        cx.observe(&focus, |_, _, cx| cx.notify()).detach();
        Self { bounds: Default::default(), widgets: Vec::new(), order: crate::workbench::widget_order(cx), focus, press: None, drag: None }
    }

    /// The widget at a point of the window, by its factory.
    pub fn widget_at(&self, position: gpui::Point<Pixels>) -> Option<&'static str> {
        self.bounds.borrow().iter().find(|(_, bounds)| bounds.contains(&position)).map(|(id, _)| *id)
    }

    /// Takes the widgets to show, and puts those that are turned on in order.
    fn show(&mut self, widgets: Vec<Widget>, cx: &App) {
        let order = self.registered(cx);
        let place = |widget: &Widget| order.iter().position(|id| *id == widget.factory());
        self.widgets = widgets.into_iter().filter(|widget| place(widget).is_some()).collect();
        self.widgets.sort_by_key(place);
        self.bounds.borrow_mut().clear();
    }
}

pub(crate) fn render(
    nav_bar: Option<Entity<crate::nav_bar::NavBar>>,
    widgets: Vec<Widget>,
    editors: &Entity<EditorArea>,
    progress: Option<Entity<crate::progress_panel::ProgressPanel>>,
    bar: &Entity<StatusBar>,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let (font_size, metrics) = font(cx);
    let top_border = cx.theme().int("StatusBar.topBorderWidth", 1);
    let content_height = content_height(&metrics, cx.theme());
    bar.update(cx, |bar, cx| bar.show(widgets, cx));
    let shown = bar.read(cx).widgets.clone();
    let mut stops = progress.as_ref().map(|panel| crate::progress_panel::ProgressPanel::stops(panel, cx)).unwrap_or_default();
    let mut items = Vec::new();
    for shown in &shown {
        let (item, stop) = widget(shown, content_height, &metrics, editors, bar, window, cx);
        items.push((shown.factory(), item));
        stops.push(stop);
    }
    let focus = bar.read(cx).focus.clone();
    focus.update(cx, |focus, cx| focus.set_stops(stops, window, cx));
    bar.update(cx, |bar, cx| {
        // The place where the widget that is dragged would land, in place of it.
        if let Some(from) = items.iter().position(|(id, _)| bar.is_dragged(id)) {
            let dragged = items.remove(from).0;
            let others: Vec<_> = items.iter().map(|(id, _)| *id).collect();
            items.insert(bar.drop_place(&others, cx), (dragged, bar.placeholder(cx)));
        }
    });
    let image = bar.read(cx).drag_image(cx);
    let scope = focus.read(cx).scope().clone();
    let theme = cx.theme();
    let content = div()
        .h(px((top_border + content_height) as f32))
        .flex_none()
        .flex()
        .relative()
        .bg(status_bar::background(theme))
        .when(top_border > 0, |d| d.border_t(px(top_border as f32)).border_color(status_bar::border_color(theme)))
        .pl(px(HORIZONTAL_PADDING))
        .pr(px(HORIZONTAL_PADDING))
        .text_size(font_size)
        .on_key_down(move |event, window, cx| focus.update(cx, |focus, cx| focus.key_down(event, window, cx)))
        .child(div().flex_1().min_w_0().h(px(content_height as f32)).child(jolt_ui::size_aware::size_aware(move |size, window, cx| {
            // `InlineLayout`: the background task on the right, the navigation bar in what is left.
            let available = f32::from(size.width);
            let height = content_height as f32;
            let panel = progress.and_then(|panel| panel.update(cx, |panel, cx| panel.build(available, height, window, cx)));
            let (taken, panel) = panel.unzip();
            let room = (available - taken.unwrap_or(crate::progress_panel::IDLE_WIDTH)).max(0.);
            div().flex().size_full().child(div().flex_none().w(px(room)).h_full().children(nav_bar)).children(panel)
        })))
        // `rightPanel.border = JBUI.Borders.emptyLeft(1)`.
        .child(div().flex().pl(px(1.)).children(items.into_iter().map(|(_, item)| item)))
        .children(image)
        .child(jolt_ui::mouse_drag::track_drag(bar.clone(), StatusBar::mouse_moved, StatusBar::mouse_released));
    jolt_ui::focus_scope::focus_scope(&scope, content)
}

/// The ring of what has the focus (`WidgetEffectRenderer.paintFocusBorder`), in an element whose hover background is `insets` from its
/// edges.
pub(crate) fn focus_ring(focus: &FocusHandle, insets: Insets, window: &Window, cx: &App) -> Option<gpui::AnyElement> {
    const ARC: f32 = 10.;
    /// How far the ring reaches past the hover background (`getFocusBorderBounds`).
    const GAP: f32 = 1.;
    let edge = |inset: i32| px(inset as f32 - GAP);
    let ring = jolt_ui::darcula::focus_ring(ARC, cx.theme());
    let ring = ring.top(edge(insets.top)).left(edge(insets.left)).bottom(edge(insets.bottom)).right(edge(insets.right));
    jolt_ui::popup_window::has_focus(focus, window).then(|| ring.into_any_element())
}

/// A text widget (`TextPanel`): the widget insets left and right, the text centered on its logical
/// bounds over the full status bar height, and a rounded hover background ([`hover_insets`]).
fn widget(
    widget: &Widget,
    height: i32,
    metrics: &FontMetrics,
    editors: &Entity<EditorArea>,
    bar: &Entity<StatusBar>,
    window: &mut Window,
    cx: &mut App,
) -> (gpui::AnyElement, Stop) {
    let factory = widget.factory();
    let id = gpui::ElementId::from(SharedString::from(format!("status-widget:{factory}")));
    let is_enabled = widget.is_enabled();
    let is_dragging = bar.read(cx).is_dragging();
    let focus = bar.read(cx).focus.read(cx).handle(factory, cx);
    let click = widget.click(editors);
    let press: crate::bar_focus::Press = {
        let (click, bar) = (click.clone(), bar.downgrade());
        std::rc::Rc::new(move |window, cx| {
            let bounds = bar.read_with(cx, |bar, _| bar.bounds.borrow().get(factory).copied());
            if let (Some(click), Ok(Some(bounds))) = (&click, bounds) {
                (click.run)(bounds, window, cx);
            }
        })
    };
    let item = match click {
        Some(Click { run, opens_popup: true }) => {
            jolt_ui::with_bounds(div(), move |bounds, window, cx| run(*bounds, window, cx)).id(id.clone())
        }
        Some(_) => {
            let press = press.clone();
            // gpui makes a click of a key that is let go, too.
            div().id(id.clone()).on_click(move |event, window, cx| {
                if !matches!(event, gpui::ClickEvent::Keyboard(_)) {
                    press(window, cx)
                }
            })
        }
        None => div().id(id.clone()),
    };
    let item = widget.help(cx).install_on(item, id, window, cx);
    let content = widget.content(height, metrics, window, cx);
    let look = match (is_enabled, is_dragging) {
        (true, false) => WidgetLook::Usual,
        // `applyWidgetEffect`: no effects during a drag.
        (true, true) => WidgetLook::Plain,
        // `TextPanel.paintComponent`.
        (false, _) => WidgetLook::Disabled,
    };
    let insets = hover_insets(cx.theme());
    let (record, presses) = (bar.read(cx).bounds.clone(), bar.clone());
    let item = framed(item, height, content, look, cx)
        .track_focus(&focus)
        // `isRequestFocusEnabled`: a click leaves the focus where it is.
        .on_any_mouse_down(|_, window, _| window.prevent_default())
        .on_mouse_down(MouseButton::Left, move |event, _, cx| {
            presses.update(cx, |bar, _| bar.press = Some(widget_drag::Press::new(factory, event.position)));
        })
        .children(focus_ring(&focus, insets, window, cx))
        .child(
            gpui::canvas(move |bounds, _, _| _ = record.borrow_mut().insert(factory, bounds), |_, _, _, _| {})
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
        );
    (item.into_any_element(), Stop { focus, is_enabled, press: Some(press), has_arrow: false })
}

impl Widget {
    /// `Component.isEnabled`: `EditorBasedStatusBarPopup`'s aren't for a file that they can't change.
    fn is_enabled(&self) -> bool {
        match self {
            Self::Endings(_, is_enabled) => *is_enabled,
            Self::Encoding(state) => state.is_enabled,
            Self::Indent(state) => state.is_enabled,
            Self::Position(_) | Self::ReadOnly(_) | Self::LanguageServices(_) | Self::ColumnMode => true,
        }
    }

    fn click(&self, editors: &Entity<EditorArea>) -> Option<Click> {
        let editors = editors.clone();
        let (run, opens_popup): (std::rc::Rc<dyn Fn(Bounds<Pixels>, &mut Window, &mut App)>, bool) = match self {
            Self::ColumnMode => return None,
            Self::Position(_) => {
                (std::rc::Rc::new(move |_, window, cx| editors.update(cx, |area, cx| area.perform_goto_line(window, cx))), false)
            }
            Self::ReadOnly(_) => {
                (std::rc::Rc::new(move |_, window, cx| editors.update(cx, |area, cx| area.toggle_read_only(window, cx))), false)
            }
            Self::LanguageServices(status) => (status.click(), true),
            Self::Indent(_) => (
                std::rc::Rc::new(move |at, window, cx| editors.update(cx, |area, cx| area.show_indents_popup(at.origin, window, cx))),
                true,
            ),
            Self::Endings(..) => (
                std::rc::Rc::new(move |at, window, cx| editors.update(cx, |area, cx| area.show_line_separators(at.origin, window, cx))),
                true,
            ),
            Self::Encoding(_) => {
                let show = move |at: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
                    editors.update(cx, |area, cx| area.show_encodings_of_window(Some(at.origin), window, cx))
                };
                (std::rc::Rc::new(show), true)
            }
        };
        Some(Click { run, opens_popup })
    }

    fn help(&self, cx: &App) -> HelpTooltip {
        match self {
            // `PositionPanel.getTooltipText` and its shortcut, Go to Line's.
            Self::Position(_) => HelpTooltip::new(ui_message("go.to.line.command.name", cx))
                .shortcut(jolt_ui::popup_menu::ActionShortcuts::text("GotoLine", cx)),
            Self::ColumnMode => HelpTooltip::new(ui_message("status.bar.column.status.tooltip.text", cx)),
            Self::LanguageServices(status) => status.help(),
            Self::ReadOnly(locked) => HelpTooltip::new(if *locked { "Make file writable" } else { "Make file read-only" }),
            // `IndentStatusBarUIContributor.createTooltip`.
            Self::Indent(state) => {
                let title = format!("{} {}", code_style_message("indent.status.bar.indent.tooltip", &[], cx), state.text);
                HelpTooltip::new(title).remark(state.remark.clone())
            }
            // `LineSeparatorPanel`: the separator escaped (`StringUtil.escapeLineBreak`).
            Self::Endings(text, _) => {
                let separator = match *text {
                    "CRLF" => "\\r\\n",
                    "CR" => "\\r",
                    _ => "\\n",
                };
                HelpTooltip::new(ide_message("tooltip.line.separator", &[separator], cx))
            }
            // `EncodingPanel.getWidgetState`.
            Self::Encoding(state) => HelpTooltip::new(state.tooltip.clone()),
        }
    }

    /// What it shows, in the color of what is around it.
    fn content(&self, height: i32, metrics: &FontMetrics, window: &Window, cx: &App) -> gpui::AnyElement {
        // `TextPanel.getPreferredSize`, a whole width.
        let (font, size) = (jolt_ui::fonts::ui_font(&cx.theme().ui_font_family), font(cx).0);
        let text = |text: SharedString| {
            let width = jolt_ui::text_metrics::java_string_width(&text, &font, size, window);
            div().flex_none().w(width).child(text_at_baseline(text, metrics.string_y(height), metrics))
        };
        match self {
            Self::Position(position) => text(position.clone()).into_any_element(),
            Self::ColumnMode => text(ui_message("status.bar.column.status.text", cx).into()).into_any_element(),
            Self::LanguageServices(status) => status.content(height, metrics, window, cx),
            Self::ReadOnly(locked) => {
                let path = if *locked { "expui/general/locked.svg" } else { "expui/general/unlocked.svg" };
                centered_icon(path, height).into_any_element()
            }
            // `CodeStyleStatusBarPanel`: the effects and `setEnabled` are the panel's, and don't reach its text.
            Self::Indent(state) => div()
                .flex()
                .text_color(status_bar::widget_foreground(cx.theme()))
                .children(state.icon.map(|path| centered_icon(path, height)))
                .child(div().w(px(INDENT_STRUT)))
                .child(text(state.text.clone()))
                .into_any_element(),
            Self::Endings(endings, _) => text((*endings).into()).into_any_element(),
            Self::Encoding(state) => text(state.text.clone()).into_any_element(),
        }
    }
}

/// How a widget looks under the mouse, or doesn't.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum WidgetLook {
    Usual,
    /// Without effects.
    Plain,
    Disabled,
}

/// An icon in the middle of a widget, on a whole pixel (`BoxLayout`, `TextPanel.WithIconAndArrows`).
fn centered_icon(path: &'static str, height: i32) -> Div {
    div().flex_none().mt(px(((height - ICON) / 2) as f32)).child(icon(path))
}

/// A widget around its content: its insets, and its look while hovered (a pressed one's is the same in the Islands themes).
fn framed(item: gpui::Stateful<Div>, height: i32, content: gpui::AnyElement, look: WidgetLook, cx: &App) -> gpui::Stateful<Div> {
    let theme = cx.theme();
    let (insets, hover_insets) = (widget_insets(theme), hover_insets(theme));
    let hover_background = status_bar::widget_hover_background(theme);
    let hover_foreground = status_bar::widget_hover_foreground(theme);
    // `TextPanel.paintComponent`: `NamedColorUtil.getInactiveTextColor` for a disabled one.
    let foreground = match look {
        WidgetLook::Disabled => theme.color_or("Component.infoForeground", 0x787878),
        WidgetLook::Usual | WidgetLook::Plain => status_bar::widget_foreground(theme),
    };
    item.group(HOVERED_WIDGET)
        .relative()
        .h(px(height as f32))
        .flex()
        .flex_none()
        .pl(px(insets.left as f32))
        .pr(px(insets.right as f32))
        .text_color(foreground)
        .when(look == WidgetLook::Usual, |item| {
            item.hover(move |s| s.text_color(hover_foreground)).child(
                div()
                    .absolute()
                    .top(px(hover_insets.top as f32))
                    .bottom(px(hover_insets.bottom as f32))
                    .left(px(hover_insets.left as f32))
                    .right(px(hover_insets.right as f32))
                    .rounded(px(HOVER_ARC / 2.))
                    .invisible()
                    .group_hover(HOVERED_WIDGET, move |s| s.visible().bg(hover_background)),
            )
        })
        .child(content)
}

/// Single-line text placed so its baseline is `baseline` pixels below the top of its row.
pub(crate) fn text_at_baseline(text: SharedString, baseline: i32, metrics: &FontMetrics) -> impl IntoElement {
    div().flex_none().whitespace_nowrap().mt(metrics.top_for_baseline(baseline)).line_height(metrics.line_height()).child(text)
}

/// A message of CodeStyleBundle.
fn code_style_message(key: &str, args: &[&str], cx: &App) -> SharedString {
    jolt_ui::popup_menu::ActionTexts::message("messages.CodeStyleBundle", key, args, cx).unwrap_or_default()
}

/// A message of UIBundle.
fn ui_message(key: &str, cx: &App) -> String {
    jolt_ui::popup_menu::ActionTexts::message("messages.UIBundle", key, &[], cx).unwrap_or_default().to_string()
}

/// A message of IdeBundle with its arguments.
fn ide_message(key: &str, args: &[&str], cx: &App) -> String {
    jolt_ui::popup_menu::ActionTexts::message("messages.IdeBundle", key, args, cx).unwrap_or_default().to_string()
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{Modifiers, MouseMoveEvent, Render, TestAppContext, VisualTestContext, WindowHandle, point};

    use super::*;

    /// A window with a status bar over a component that has the focus.
    struct Frame {
        bar: Entity<StatusBar>,
        editors: Entity<EditorArea>,
        rest: FocusHandle,
        widgets: Rc<RefCell<Vec<Widget>>>,
    }

    impl Render for Frame {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let widgets = self.widgets.borrow().clone();
            let rest = div().id("rest").flex_1().track_focus(&self.rest);
            div().size_full().flex().flex_col().child(rest).child(render(None, widgets, &self.editors, None, &self.bar, window, cx))
        }
    }

    fn all() -> Vec<Widget> {
        let encoding = crate::editor_area::encodings::EncodingState { text: "UTF-8".into(), tooltip: "".into(), is_enabled: true };
        let indent = crate::editor_area::indents::IndentState { text: "4 spaces".into(), is_enabled: true, ..Default::default() };
        vec![
            Widget::Position("1:1".into()),
            Widget::Endings("LF", false),
            Widget::Encoding(encoding),
            Widget::Indent(indent),
            Widget::ReadOnly(false),
        ]
    }

    fn open(cx: &mut TestAppContext) -> (WindowHandle<Frame>, Rc<RefCell<Vec<Widget>>>) {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let widgets = Rc::new(RefCell::new(all()));
        let shown = widgets.clone();
        let window = cx.add_window(|window, cx| {
            let bar = cx.new(StatusBar::new);
            cx.observe(&bar, |_, _, cx| cx.notify()).detach();
            let rest = cx.focus_handle();
            window.focus(&rest, cx);
            Frame { bar, editors: cx.new(|cx| EditorArea::new("/nowhere".into(), cx)), rest, widgets: shown }
        });
        cx.run_until_parked();
        (window, widgets)
    }

    /// The widgets from left to right, and the one with the focus.
    fn state(window: WindowHandle<Frame>, cx: &mut TestAppContext) -> (Vec<&'static str>, Option<&'static str>) {
        // One frame for the change, another one for what drawing it brings.
        for _ in 0..2 {
            cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear(cx)).unwrap();
            cx.run_until_parked();
        }
        window
            .update(cx, |frame, window, cx| {
                let bar = frame.bar.read(cx);
                let mut places: Vec<_> = bar.bounds.borrow().iter().map(|(id, bounds)| (f32::from(bounds.left()) as i32, *id)).collect();
                places.sort();
                let focused = all().iter().map(Widget::factory).find(|id| bar.focus.read(cx).handle(*id, cx).is_focused(window));
                (places.into_iter().map(|(_, id)| id).collect(), focused)
            })
            .unwrap()
    }

    #[gpui::test]
    fn the_keyboard_goes_through_the_widgets(cx: &mut TestAppContext) {
        let (window, widgets) = open(cx);
        let focus_first = |cx: &mut TestAppContext| {
            window
                .update(cx, |frame, window, cx| frame.bar.read(cx).focus.clone().update(cx, |focus, cx| focus.focus_first(window, cx)))
                .unwrap()
        };
        let press = |keys: &str, cx: &mut TestAppContext| {
            cx.simulate_keystrokes(window.into(), keys);
            state(window, cx).1
        };
        assert_eq!(state(window, cx).1, None);
        focus_first(cx);
        assert_eq!(state(window, cx).1, Some("Position"));
        // Past the one that is disabled, and round.
        let forward = ["tab", "right", "tab", "tab"].map(|key| press(key, cx));
        assert_eq!(forward, [Some("Encoding"), Some("CodeStyleStatusBarWidget"), Some("ReadOnlyAttribute"), Some("Position")]);
        assert_eq!(["shift-tab", "left"].map(|key| press(key, cx)), [Some("ReadOnlyAttribute"), Some("CodeStyleStatusBarWidget")]);
        // The focus goes on from a widget that goes away.
        widgets.borrow_mut().remove(3);
        window.update(cx, |_, _, cx| cx.notify()).unwrap();
        assert_eq!(state(window, cx).1, Some("ReadOnlyAttribute"));
        // Focus Status Bar does nothing with the focus in it.
        focus_first(cx);
        assert_eq!(state(window, cx).1, Some("ReadOnlyAttribute"));
        assert_eq!(press("escape", cx), None);
        assert!(window.update(cx, |frame, window, _| frame.rest.is_focused(window)).unwrap());
    }

    #[gpui::test]
    fn a_widget_is_dragged_to_another_place(cx: &mut TestAppContext) {
        let (window, _) = open(cx);
        let (before, _) = state(window, cx);
        let bounds = |id: &str, cx: &mut TestAppContext| {
            window.update(cx, |frame, _, cx| frame.bar.read(cx).bounds.borrow().get(id).copied()).unwrap().unwrap()
        };
        let (encoding, last) = (bounds("Encoding", cx), bounds("ReadOnlyAttribute", cx));
        let mut mouse = VisualTestContext::from_window(window.into(), cx);
        let from = encoding.center();
        let drag = |to: gpui::Point<Pixels>, mouse: &mut VisualTestContext| {
            mouse.simulate_event(MouseMoveEvent { position: to, pressed_button: Some(MouseButton::Left), modifiers: Modifiers::none() });
        };
        let is_dragging = |cx: &mut TestAppContext| window.update(cx, |frame, _, cx| frame.bar.read(cx).is_dragging()).unwrap();
        // A few points are a click.
        mouse.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
        drag(from + point(px(6.), px(0.)), &mut mouse);
        assert!(!is_dragging(cx));
        drag(from + point(px(7.), px(0.)), &mut mouse);
        assert!(is_dragging(cx));
        // Its place shows while it is dragged, not itself.
        assert_eq!(state(window, cx).0, ["Position", "LineSeparator", "CodeStyleStatusBarWidget", "ReadOnlyAttribute"]);
        cx.simulate_keystrokes(window.into(), "escape");
        assert!(!is_dragging(cx));
        assert_eq!(state(window, cx).0, before);
        // Escape was the end of it, whatever the mouse does until its button is let go.
        drag(last.center() + point(px(30.), px(0.)), &mut mouse);
        mouse.simulate_mouse_up(last.center() + point(px(30.), px(0.)), MouseButton::Left, Modifiers::none());
        assert_eq!(state(window, cx).0, before);

        mouse.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
        drag(last.center() + point(px(30.), px(0.)), &mut mouse);
        mouse.simulate_mouse_up(last.center() + point(px(30.), px(0.)), MouseButton::Left, Modifiers::none());
        let after = ["Position", "LineSeparator", "CodeStyleStatusBarWidget", "ReadOnlyAttribute", "Encoding"];
        assert_eq!(state(window, cx).0, after);
        // It is kept for the next frame, counted with the widgets that are turned on and have nothing to show.
        assert_eq!(cx.update(|cx| crate::workbench::widget_order(cx).0), [("Encoding".to_owned(), 6)].into());
    }
}
