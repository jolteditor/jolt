// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/EditorBasedStatusBarPopup.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/PositionPanel.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/ToggleReadOnlyAttributePanel.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/IdeStatusBarImpl.kt (size and borders)
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/TextPanel.kt (text widgets)
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/WidgetEffectRenderer.kt (hover)
// - platform/lang-impl/src/com/intellij/psi/codeStyle/statusbar/CodeStyleStatusBarPanel.java (the indent)
// - platform/navbar/frontend/src/ui/NavBarItemComponent.kt and ui.kt (breadcrumbs)
// - platform/util/ui/src/com/intellij/util/ui/JBUI.java (CurrentTheme.StatusBar)

//! The status bar: breadcrumbs of the open file on the left, text widgets on the right.

use gpui::{
    App, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder as _, px,
};
use jolt_ui::current_theme::status_bar;
use jolt_ui::icons::{general, nodes};
use jolt_ui::{ActiveTheme, FontMetrics, Insets, Theme, icon};

/// One breadcrumb: its icon and text.
pub struct Crumb {
    /// None for a folder between the module and the file (`NavBarItemComponent.effectiveIcon`).
    pub icon: Option<&'static str>,
    pub text: SharedString,
}

const ICON: i32 = 16;
/// `minIconHeight`: 18 + 1 + 1.
const MIN_ICON_HEIGHT: i32 = 20;
/// `JBUI.Borders.empty(0, 10)` around the status bar's content.
const HORIZONTAL_PADDING: f32 = 10.;
/// `NavBarItemComponent.iconTextGap`.
const NAV_ICON_TEXT_GAP: f32 = 4.;
/// `JBUI.CurrentTheme.StatusBar.Widget.border()` in the New UI.
pub(crate) const WIDGET_INSETS: Insets = Insets::new(6, 8, 6, 8);
/// `CodeStyleStatusBarPanel`'s strut, between its icon and its text.
const INDENT_STRUT: f32 = 4.;
/// The corner arc of a hovered widget (`WidgetEffectRenderer.paintHover`).
const HOVER_ARC: f32 = 4.;
/// The group of a widget and its hover background.
const HOVERED_WIDGET: &str = "status-widget";

pub(crate) enum Widget {
    Position(SharedString),
    Endings(&'static str),
    Encoding(&'static str),
    Indent(crate::editor_area::indents::IndentState),
    ReadOnly(bool),
    LanguageServices(crate::language_service_widget::StatusIcon),
}

/// `IdeStatusBarImpl.getPreferredSize`: the top border, then the larger of the icon height and
/// `TextPanel.computeTextHeight()` with the widget insets.
pub(crate) fn height(cx: &App) -> f32 {
    let (_, metrics) = font(cx);
    (cx.theme().int("StatusBar.topBorderWidth", 1) + content_height(&metrics)) as f32
}

/// `WidgetEffectRenderer.calcHoverInsetsCorrection`: how far the hover background is from a widget's
/// edges: the widget's own insets less `StatusBar.Widget.hoverInsets`, which it reaches past the
/// widget's content.
pub(crate) fn hover_insets(theme: &Theme) -> Insets {
    let hover = theme.defaults().insets("StatusBar.Widget.hoverInsets").unwrap_or(Insets::new(3, 4, 1, 4));
    let correct = |own: i32, hover: i32| (own - hover).max(0);
    Insets::new(
        correct(WIDGET_INSETS.top, hover.top),
        correct(WIDGET_INSETS.left, hover.left),
        correct(WIDGET_INSETS.bottom, hover.bottom),
        correct(WIDGET_INSETS.right, hover.right),
    )
}

pub(crate) fn font(cx: &App) -> (gpui::Pixels, FontMetrics) {
    let theme = cx.theme();
    let size = theme.ui_font_size + px(theme.int("StatusBar.fontSizeOffset", 0) as f32);
    (size, FontMetrics::new(&theme.ui_font_family, size, FontWeight::NORMAL, cx))
}

fn content_height(metrics: &FontMetrics) -> i32 {
    MIN_ICON_HEIGHT.max(metrics.height + WIDGET_INSETS.top + WIDGET_INSETS.bottom)
}

pub(crate) fn render(
    crumbs: Vec<Crumb>,
    widgets: Vec<Widget>,
    editors: &gpui::Entity<crate::editor_area::EditorArea>,
    progress: Option<gpui::Entity<crate::progress_panel::ProgressPanel>>,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let (font_size, metrics) = font(cx);
    let top_border = cx.theme().int("StatusBar.topBorderWidth", 1);
    let content_height = content_height(&metrics);
    let widgets: Vec<_> = widgets
        .into_iter()
        .enumerate()
        .map(|(index, text)| widget(index, text, content_height, &metrics, editors.clone(), window, cx).into_any_element())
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
            // `InlineLayout`: the background task on the right, the breadcrumbs in what is left.
            let available = f32::from(size.width);
            let height = content_height as f32;
            let panel = progress.and_then(|panel| panel.update(cx, |panel, cx| panel.build(available, height, window, cx)));
            let (taken, panel) = panel.unzip();
            let room = (available - taken.unwrap_or(0.)).max(0.);
            // `NavBarIdeView`'s crumbs navigate and open popups; these only show the path.
            let crumbs = jolt_ui::unported::Unported::unported(breadcrumbs(crumbs, &metrics, cx.theme()).relative());
            div().flex().size_full().child(div().flex().flex_none().w(px(room)).overflow_hidden().child(crumbs)).children(panel)
        })))
        // `rightPanel.border = JBUI.Borders.emptyLeft(1)`.
        .child(div().flex().pl(px(1.)).children(widgets))
}

/// The breadcrumbs (`NewNavBarPanel`): a `FlowLayout(LEFT, 0, 0)` row inside
/// `StatusBar.Breadcrumbs.navBarInsets`, so items sit at the top inset at their preferred height
/// rather than centered in the bar.
///
/// Each item (`NavBarItemComponent`, New UI) is a chevron unless it is the first, then
/// `StatusBar.Breadcrumbs.chevronInset`, the icon, `iconTextGap` and the text, inside the item's
/// `ipad` (`StatusBar.Breadcrumbs.itemBackgroundInsets`). Its preferred height
/// (`SimpleColoredComponent.computePreferredHeight`) is the `ipad` plus the larger of the icon and
/// the font height; icons and chevrons are centered on that height and the text baseline follows
/// `getTextBaseLine` within the item less its `ipad`.
fn breadcrumbs(crumbs: Vec<Crumb>, metrics: &FontMetrics, theme: &Theme) -> Div {
    let nav_insets = theme.defaults().insets("StatusBar.Breadcrumbs.navBarInsets").unwrap_or(Insets::new(3, 0, 4, 4));
    let ipad = theme.defaults().insets("StatusBar.Breadcrumbs.itemBackgroundInsets").unwrap_or(Insets::new(2, 4, 2, 4));
    let chevron_inset = theme.int("StatusBar.Breadcrumbs.chevronInset", 0);
    let item_height = ipad.top + ipad.bottom + ICON.max(metrics.height);
    let baseline = ipad.top + metrics.colored_component_baseline(item_height - ipad.top - ipad.bottom);

    div()
        .flex()
        .flex_none()
        .items_start()
        .pt(px(nav_insets.top as f32))
        .pl(px(nav_insets.left as f32))
        .pr(px(nav_insets.right as f32))
        .text_color(status_bar::breadcrumbs_foreground(theme))
        .children(crumbs.into_iter().enumerate().map(|(index, crumb)| {
            let is_module = crumb.icon == Some(nodes::MODULE_8X8);
            let icon_size = if is_module { 8 } else { ICON };
            // The 8x8 module icon is drawn one pixel below center.
            let icon_top = (item_height - icon_size) / 2 + if is_module { 1 } else { 0 };
            div()
                .h(px(item_height as f32))
                .flex()
                .flex_none()
                .items_start()
                .when(index > 0, |d| {
                    d.child(div().mt(px(((item_height - ICON) / 2) as f32)).child(icon(general::CHEVRON_RIGHT)))
                        .child(div().w(px(chevron_inset as f32)))
                })
                .child(div().w(px(ipad.left as f32)))
                .when_some(crumb.icon, |d, path| {
                    d.child(div().mt(px(icon_top as f32)).child(icon(path).size(px(icon_size as f32))))
                        .child(div().w(px(NAV_ICON_TEXT_GAP)))
                })
                .child(text_at_baseline(crumb.text, baseline, metrics))
                .child(div().w(px(ipad.right as f32)))
        }))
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
        Widget::Endings(_) | Widget::Encoding(_) => {
            let (Widget::Endings(text) | Widget::Encoding(text)) = widget else { unreachable!() };
            let lines = matches!(widget, Widget::Endings(_));
            let item = jolt_ui::with_bounds(div(), move |bounds, window, cx| {
                editors.update(cx, |ed, cx| ed.format_menu(lines, bounds.origin, window, cx));
            });
            let label = text_at_baseline(text.into(), metrics.string_y(height), metrics);
            let help = match widget {
                // `LineSeparatorPanel`: the separator escaped (`StringUtil.escapeLineBreak`).
                Widget::Endings(text) => {
                    let separator = match text {
                        "CRLF" => "\\r\\n",
                        "CR" => "\\r",
                        _ => "\\n",
                    };
                    ide_message("tooltip.line.separator", &[separator], cx)
                }
                // `EncodingPanel.getWidgetState`.
                _ => ide_message("status.bar.text.file.encoding", &[text], cx),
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
    let hover_insets = hover_insets(theme);
    let hover_background = status_bar::widget_hover_background(theme);
    let hover_foreground = status_bar::widget_hover_foreground(theme);
    let foreground = status_bar::widget_foreground(theme);
    item.group(HOVERED_WIDGET)
        .relative()
        .h(px(height as f32))
        .flex()
        .flex_none()
        .pl(px(WIDGET_INSETS.left as f32))
        .pr(px(WIDGET_INSETS.right as f32))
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
