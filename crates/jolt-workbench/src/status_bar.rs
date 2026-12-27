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

use gpui::{
    App, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder as _, px,
};
use jolt_ui::current_theme::status_bar;
use jolt_ui::{ActiveTheme, FontMetrics, Insets, Theme, icon};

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

/// Where a status bar's widgets are, by their factories.
pub(crate) type WidgetBounds = std::rc::Rc<std::cell::RefCell<std::collections::HashMap<&'static str, gpui::Bounds<gpui::Pixels>>>>;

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

pub(crate) fn render(
    nav_bar: Option<gpui::Entity<crate::nav_bar::NavBar>>,
    widgets: Vec<Widget>,
    editors: &gpui::Entity<crate::editor_area::EditorArea>,
    progress: Option<gpui::Entity<crate::progress_panel::ProgressPanel>>,
    bounds: &WidgetBounds,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let (font_size, metrics) = font(cx);
    let top_border = cx.theme().int("StatusBar.topBorderWidth", 1);
    let content_height = content_height(&metrics, cx.theme());
    bounds.borrow_mut().clear();
    let shown: Vec<_> = widgets.into_iter().filter(|widget| crate::workbench::is_widget_on(widget.factory(), cx)).collect();
    let widgets: Vec<_> = shown
        .into_iter()
        .enumerate()
        .map(|(index, shown)| {
            let (factory, record) = (shown.factory(), bounds.clone());
            let content = widget(index, shown, content_height, &metrics, editors.clone(), window, cx);
            div().relative().flex_none().child(content).child(
                gpui::canvas(move |bounds, _, _| _ = record.borrow_mut().insert(factory, bounds), |_, _, _, _| {})
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
            )
        })
        .collect();
    let theme = cx.theme();
    div()
        .h(px((top_border + content_height) as f32))
        .flex_none()
        .flex()
        .bg(status_bar::background(theme))
        .when(top_border > 0, |d| d.border_t(px(top_border as f32)).border_color(status_bar::border_color(theme)))
        .pl(px(HORIZONTAL_PADDING))
        .pr(px(HORIZONTAL_PADDING))
        .text_size(font_size)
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
        .child(div().flex().pl(px(1.)).children(widgets))
}

/// A text widget (`TextPanel`): the widget insets left and right, the text centered on its logical
/// bounds over the full status bar height, and a rounded hover background ([`hover_insets`]).
fn widget(
    index: usize,
    widget: Widget,
    height: i32,
    metrics: &FontMetrics,
    editors: gpui::Entity<crate::editor_area::EditorArea>,
    window: &mut Window,
    cx: &mut App,
) -> gpui::AnyElement {
    let id = ("status-widget", index);
    let (item, content) = match widget {
        Widget::Position(text) => {
            // `PositionPanel.getTooltipText` and its shortcut, Go to Line's.
            let help = jolt_ui::help_tooltip::HelpTooltip::new(ui_message("go.to.line.command.name", cx))
                .shortcut(jolt_ui::popup_menu::ActionShortcuts::text("GotoLine", cx));
            let item = help.install_on(div().id(id), id, window, cx).on_click(move |_, window, cx| {
                editors.update(cx, |area, cx| area.perform_goto_line(window, cx));
            });
            (item, text_at_baseline(text, metrics.string_y(height), metrics).into_any_element())
        }
        Widget::ColumnMode => {
            let help = jolt_ui::help_tooltip::HelpTooltip::new(ui_message("status.bar.column.status.tooltip.text", cx));
            let text = ui_message("status.bar.column.status.text", cx);
            let label = text_at_baseline(text.into(), metrics.string_y(height), metrics);
            (help.install_on(div().id(id), id, window, cx), label.into_any_element())
        }
        Widget::LanguageServices(status) => return status.render(id, height, metrics, window, cx),
        Widget::ReadOnly(locked) => {
            let help = if locked { "Make file writable" } else { "Make file read-only" };
            let item = jolt_ui::with_help(div().id(id), id, help, window, cx).on_click(move |_, window, cx| {
                editors.update(cx, |area, cx| area.toggle_read_only(window, cx));
            });
            let path = if locked { "expui/general/locked.svg" } else { "expui/general/unlocked.svg" };
            (item, centered_icon(path, height).into_any_element())
        }
        Widget::Indent(state) => {
            // `IndentStatusBarUIContributor.createTooltip`.
            let title = format!("{} {}", code_style_message("indent.status.bar.indent.tooltip", &[], cx), state.text);
            let item = jolt_ui::with_bounds(div(), move |bounds, window, cx| {
                editors.update(cx, |area, cx| area.show_indents_popup(bounds.origin, window, cx));
            });
            let content = div()
                .flex()
                .children(state.icon.map(|path| centered_icon(path, height)))
                .child(div().w(px(INDENT_STRUT)))
                .child(text_at_baseline(state.text, metrics.string_y(height), metrics));
            let help = jolt_ui::help_tooltip::HelpTooltip::new(title).remark(state.remark);
            (help.install_on(item.id(id), id, window, cx), content.into_any_element())
        }
        Widget::Endings(..) | Widget::Encoding(_) => {
            let is_encoding = matches!(widget, Widget::Encoding(_));
            let (text, is_enabled) = match &widget {
                Widget::Encoding(state) => (state.text.clone(), state.is_enabled),
                Widget::Endings(text, is_enabled) => (SharedString::from(*text), *is_enabled),
                _ => unreachable!(),
            };
            let item = jolt_ui::with_bounds(div(), move |bounds, window, cx| {
                editors.update(cx, |area, cx| match is_encoding {
                    true => area.show_encodings_of_window(Some(bounds.origin), window, cx),
                    false => area.show_line_separators(bounds.origin, window, cx),
                });
            });
            // `TextPanel.paintComponent`: `NamedColorUtil.getInactiveTextColor` for a disabled one.
            let inactive = cx.theme().color_or("Component.infoForeground", 0x787878);
            let label = text_at_baseline(text, metrics.string_y(height), metrics);
            let label = div().when(!is_enabled, |label| label.text_color(inactive)).child(label);
            let help = match widget {
                // `LineSeparatorPanel`: the separator escaped (`StringUtil.escapeLineBreak`).
                Widget::Endings(text, _) => {
                    let separator = match text {
                        "CRLF" => "\\r\\n",
                        "CR" => "\\r",
                        _ => "\\n",
                    };
                    ide_message("tooltip.line.separator", &[separator], cx)
                }
                // `EncodingPanel.getWidgetState`.
                Widget::Encoding(state) => state.tooltip.into(),
                _ => unreachable!(),
            };
            (jolt_ui::help_tooltip::HelpTooltip::new(help).install_on(item.id(id), id, window, cx), label.into_any_element())
        }
    };
    framed(item, height, content, cx).into_any_element()
}

/// An icon in the middle of a widget, on a whole pixel (`BoxLayout`, `TextPanel.WithIconAndArrows`).
fn centered_icon(path: &'static str, height: i32) -> Div {
    div().flex_none().mt(px(((height - ICON) / 2) as f32)).child(icon(path))
}

/// A widget around its content: its insets, and its look while hovered.
pub(crate) fn framed(item: gpui::Stateful<Div>, height: i32, content: gpui::AnyElement, cx: &App) -> gpui::Stateful<Div> {
    let theme = cx.theme();
    let (insets, hover_insets) = (widget_insets(theme), hover_insets(theme));
    let hover_background = status_bar::widget_hover_background(theme);
    let hover_foreground = status_bar::widget_hover_foreground(theme);
    let foreground = status_bar::widget_foreground(theme);
    item.group(HOVERED_WIDGET)
        .relative()
        .h(px(height as f32))
        .flex()
        .flex_none()
        .pl(px(insets.left as f32))
        .pr(px(insets.right as f32))
        .text_color(foreground)
        .hover(move |s| s.text_color(hover_foreground))
        .child(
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
