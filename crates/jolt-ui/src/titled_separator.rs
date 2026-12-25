// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/TitledSeparator.java
// - platform/platform-api/src/com/intellij/ui/border/IdeaTitledBorder.java
// - platform/platform-impl/src/com/intellij/ui/dsl/builder/impl/CollapsibleTitledSeparatorImpl.kt
// - platform/platform-impl/src/com/intellij/ui/dsl/builder/impl/CollapsibleRowImpl.kt
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaSeparatorUI.java

//! A group's title (`TitledSeparator`): the label, then a line from 6 pixels after it to the right
//! edge, centered on the label below a 2 pixel inset; 7 pixels above and 5 below.

use gpui::{
    App, Div, ElementId, FontWeight, InteractiveElement as _, IntoElement, MouseButton, ParentElement, RenderOnce, SharedString, Styled,
    Window, div, prelude::FluentBuilder as _, px,
};

use crate::text_metrics::java_string_width;
use crate::{ActiveTheme, FontMetrics};

pub const TOP_INSET: f32 = 7.;
pub const BOTTOM_INSET: f32 = 5.;
/// The line's gap after the label.
pub const SEPARATOR_LEFT_INSET: f32 = 6.;
/// The separator's inset above, which shifts the line's centering on the label.
const SEPARATOR_TOP_INSET: i32 = 2;
/// A horizontal `JSeparator`'s preferred height; its line is its second row.
const SEPARATOR_HEIGHT: i32 = 3;

/// `UIUtil.DEFAULT_VGAP`.
const DEFAULT_VGAP: f32 = 4.;
/// `IdeBorderFactory.TITLED_BORDER_INDENT` and `TITLED_BORDER_BOTTOM_INSET`.
const BORDER_INDENT: f32 = 20.;
const BORDER_BOTTOM: f32 = 10.;

/// A horizontal `JSeparator` (`DarculaSeparatorUI`).
pub fn horizontal_separator(cx: &App) -> gpui::Div {
    let color = cx.theme().color_or("Separator.separatorColor", 0x33353B);
    div().h(px(SEPARATOR_HEIGHT as f32)).w_full().flex_none().pt(px(1.)).child(div().h(px(1.)).w_full().bg(color))
}

pub struct TitledSeparator {
    title: SharedString,
}

impl TitledSeparator {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self { title: title.into() }
    }

    fn metrics(cx: &App) -> FontMetrics {
        let theme = cx.theme();
        FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx)
    }

    pub fn height(cx: &App) -> f32 {
        TOP_INSET + Self::metrics(cx).height as f32 + BOTTOM_INSET
    }

    /// Where the line is below the label's top: the separator centered in the label's row under
    /// its top inset (`GridBagLayout`), then its line a row in.
    pub fn line_offset(cx: &App) -> f32 {
        let label = Self::metrics(cx).height;
        (SEPARATOR_TOP_INSET + (label - SEPARATOR_TOP_INSET - SEPARATOR_HEIGHT) / 2 + 1) as f32
    }

    /// The separator, `width` wide.
    pub fn render(self, width: f32, window: &Window, cx: &App) -> Div {
        self.render_with_line(Self::line_offset(cx), width, window, cx)
    }

    /// The insets of a border with this title (`IdeaTitledBorder.getBorderInsets`), from the top, left and bottom.
    pub fn border_insets(cx: &App) -> (f32, f32, f32) {
        let label = Self::metrics(cx).height as f32;
        (label + DEFAULT_VGAP + BOTTOM_INSET + TOP_INSET, BORDER_INDENT, BORDER_BOTTOM)
    }

    /// The title at the top of a border `width` wide, the line where `IdeaTitledBorder.paintBorder` has it.
    pub fn render_border(self, width: f32, window: &Window, cx: &App) -> Div {
        self.render_with_line((Self::metrics(cx).height / 2) as f32, width, window, cx)
    }

    fn render_with_line(self, line_offset: f32, width: f32, window: &Window, cx: &App) -> Div {
        let theme = cx.theme();
        let metrics = Self::metrics(cx);
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let label_width = f32::from(java_string_width(&self.title, &font, theme.ui_font_size, window));
        let line_x = label_width + SEPARATOR_LEFT_INSET;
        div()
            .relative()
            .w(px(width))
            .h(px(Self::height(cx)))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(metrics.top_for_baseline(metrics.label_baseline(TOP_INSET as i32, metrics.height)))
                    .line_height(metrics.line_height())
                    .whitespace_nowrap()
                    .text_color(theme.color_or("Label.foreground", 0xD1D3D9))
                    .child(self.title),
            )
            .child(
                div()
                    .absolute()
                    .left(px(line_x))
                    .top(px(TOP_INSET + line_offset))
                    .w(px((width - line_x).max(0.)))
                    .h(px(1.))
                    .bg(theme.color_or("Group.separatorColor", 0x33353B)),
            )
    }
}

/// The insets of a collapsible group's label, which leave room for its focus border (`TitleSelectionBorder.getInsets`), and
/// those outside that border (`getOutsideFrameInsets`): from the top, left, bottom and right.
const COLLAPSIBLE_INSETS: (f32, f32, f32, f32) = (TOP_INSET, 3., BOTTOM_INSET, SEPARATOR_LEFT_INSET);
const FOCUS_INSETS: (f32, f32, f32, f32) = (6., 2., 2., 3.);
/// The arrow (`UIUtil.getTreeCollapsedIcon`) and the gap after it (`JLabel.iconTextGap`).
const ARROW_SIZE: f32 = 16.;
const ARROW_GAP: f32 = 4.;

type ToggleHandler = Box<dyn Fn(bool, &mut Window, &mut App)>;

/// The title of a group that opens and closes (`Panel.collapsibleGroup`): an arrow before the text and the line after it. A
/// click anywhere on it toggles the group, as Space does while its label has the focus.
#[derive(IntoElement)]
pub struct CollapsibleSeparator {
    id: ElementId,
    title: SharedString,
    expanded: bool,
    width: f32,
    on_toggle: ToggleHandler,
}

impl CollapsibleSeparator {
    /// What its left inset takes, by which it starts left of the group (`VISUAL_PADDINGS`).
    pub const LEFT_INSET: f32 = COLLAPSIBLE_INSETS.1;

    pub fn new(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        expanded: bool,
        width: f32,
        on_toggle: impl Fn(bool, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self { id: id.into(), title: title.into(), expanded, width, on_toggle: Box::new(on_toggle) }
    }

    /// The label's width with its insets, after which the line starts.
    pub fn label_width(title: &str, window: &Window, cx: &App) -> f32 {
        let theme = cx.theme();
        let text = java_string_width(title, &crate::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size, window);
        COLLAPSIBLE_INSETS.1 + ARROW_SIZE + ARROW_GAP + f32::from(text) + COLLAPSIBLE_INSETS.3
    }

    /// The label's insets, from the top, left, bottom and right.
    pub fn label_insets() -> (f32, f32, f32, f32) {
        COLLAPSIBLE_INSETS
    }
}

impl RenderOnce for CollapsibleSeparator {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = crate::button::take_focus(&self.id, None, true, window, cx);
        let focused = focus.as_ref().is_some_and(|focus| focus.is_focused(window)) && window.is_window_active();
        let label_width = Self::label_width(&self.title, window, cx);
        let height = TitledSeparator::height(cx);
        let metrics = TitledSeparator::metrics(cx);
        let line_y = TOP_INSET + TitledSeparator::line_offset(cx);
        let theme = cx.theme();
        let (top, left, bottom, right) = FOCUS_INSETS;
        let color = theme.color_or("Label.foreground", 0xD1D3D9);
        let arrow = if self.expanded { "expui/general/chevronDown.svg" } else { "expui/general/chevronRight.svg" };
        let (expanded, on_toggle) = (self.expanded, std::rc::Rc::new(self.on_toggle));
        let on_key = on_toggle.clone();
        div()
            .id(self.id)
            .relative()
            .w(px(self.width))
            .h(px(height))
            .cursor_pointer()
            .when_some(focus, |separator, focus| separator.track_focus(&focus))
            // The label takes no focus from a press.
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_mouse_up(MouseButton::Left, move |_, window, cx| on_toggle(!expanded, window, cx))
            // `CollapsiblePanel-toggle`.
            .on_key_down(move |event, window, cx| {
                if event.keystroke.key == "space" && !event.keystroke.modifiers.modified() {
                    cx.stop_propagation();
                    on_key(!expanded, window, cx);
                }
            })
            .when(focused, |separator| {
                let color = theme.color_chain(&["Link.focusedBorderColor", "Component.focusedBorderColor"], 0x466D94);
                separator.child(
                    div()
                        .absolute()
                        .left(px(left))
                        .top(px(top))
                        .w(px(label_width - left - right))
                        .h(px(height - top - bottom))
                        // `RoundedLineBorder` with an arc of 4 (`ide.link.button.focus.round.arc`).
                        .rounded(px(2.))
                        .border_1()
                        .border_color(color),
                )
            })
            .child(
                div()
                    .absolute()
                    .left(px(COLLAPSIBLE_INSETS.1))
                    .top(px(TOP_INSET + ((metrics.height as f32 - ARROW_SIZE) / 2.).floor()))
                    .child(crate::icon(arrow)),
            )
            .child(
                div()
                    .absolute()
                    .left(px(COLLAPSIBLE_INSETS.1 + ARROW_SIZE + ARROW_GAP))
                    .top(metrics.top_for_baseline(metrics.label_baseline(TOP_INSET as i32, metrics.height)))
                    .line_height(metrics.line_height())
                    .whitespace_nowrap()
                    .text_color(color)
                    .child(self.title),
            )
            .child(
                div()
                    .absolute()
                    .left(px(label_width))
                    .top(px(line_y))
                    .w(px((self.width - label_width).max(0.)))
                    .h(px(1.))
                    .bg(theme.color_or("Group.separatorColor", 0x33353B)),
            )
    }
}
