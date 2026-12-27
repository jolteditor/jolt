// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/openapi/actionSystem/ex/ComboBoxAction.java (ComboBoxButton)
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/ComboBoxButtonUI.java

//! A small button that shows what is chosen and opens a list to choose from (`ComboBoxAction`).

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, Bounds, ElementId, FocusHandle, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels, Point, RenderOnce,
    SharedString, Size, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};

use crate::button::{SMALL_INSETS, small_body, take_focus, with_focus};
use crate::java2d::Segment;
use crate::text_metrics::java_string_width;
use crate::{ActiveTheme, FontMetrics, Icon};

/// `setMargin`: left and right.
const MARGIN: (f32, f32) = (8., 5.);
/// `ActionToolbar.DEFAULT_MINIMUM_BUTTON_SIZE`.
const BODY_HEIGHT: f32 = 22.;
/// The button's icon, and the arrow's place.
const ICON: f32 = 16.;
/// `AbstractButton.iconTextGap`.
const ICON_TEXT_GAP: f32 = 4.;

/// `createCustomComponent`: the room at the button's sides in its panel.
pub(crate) const PANEL_INSET: f32 = 3.;

type OpenHandler = Rc<dyn Fn(Bounds<Pixels>, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct ComboBoxButton {
    id: ElementId,
    icon: Option<Icon>,
    /// The gap that an icon has to the text, without one.
    icon_gap: bool,
    text: SharedString,
    enabled: bool,
    /// The size of the table's cell that it fills.
    cell: Option<Size<f32>>,
    focus: Option<FocusHandle>,
    /// Whether it opens as soon as it shows, by the press that put it into a cell.
    opens: Option<Rc<Cell<bool>>>,
    on_open: OpenHandler,
}

impl ComboBoxButton {
    /// `on_open` gets the button's bounds in the window.
    pub fn new(
        id: impl Into<ElementId>,
        icon: Option<Icon>,
        text: impl Into<SharedString>,
        on_open: impl Fn(Bounds<Pixels>, &mut Window, &mut App) + 'static,
    ) -> Self {
        let icon_gap = icon.is_some();
        let (id, text, on_open) = (id.into(), text.into(), Rc::new(on_open));
        Self { id, icon, icon_gap, text, enabled: true, cell: None, focus: None, opens: None, on_open }
    }

    /// Without an icon it has `EmptyIcon.ICON_0`, which has no room of its own, but the gap to the text.
    pub fn with_icon_gap(mut self) -> Self {
        self.icon_gap = true;
        self
    }

    /// As the editor of a table's cell of this size, with the focus handle `focus`. It opens at once while `opens` is set, which it
    /// takes back.
    pub fn in_cell(mut self, size: Size<f32>, focus: FocusHandle, opens: Rc<Cell<bool>>) -> Self {
        (self.cell, self.focus, self.opens) = (Some(size), Some(focus), Some(opens));
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// `JBUI.Fonts.toolbarSmallComboBoxFont`: a label's of size 11, where the usual one is 13.
    fn font_size(cx: &App) -> Pixels {
        cx.theme().ui_font_size * (11. / 13.)
    }

    /// The preferred size (`getDarculaButtonSize`).
    fn size(&self, window: &Window, cx: &App) -> (f32, f32) {
        if let Some(cell) = self.cell {
            return (cell.width, cell.height);
        }
        let text = java_string_width(&self.text, &crate::fonts::ui_font(&cx.theme().ui_font_family), Self::font_size(cx), window);
        let width = self.text_left() - MARGIN.0 + f32::from(text) + SMALL_INSETS.0;
        (width + ICON_TEXT_GAP + ICON + MARGIN.0 + MARGIN.1, BODY_HEIGHT + 2. * SMALL_INSETS.1)
    }

    /// The text's left, after the icon and its gap.
    fn text_left(&self) -> f32 {
        let icon = if self.icon.is_some() { ICON } else { 0. };
        SMALL_INSETS.0 + MARGIN.0 + icon + if self.icon_gap { ICON_TEXT_GAP } else { 0. }
    }

    /// Where the popup of a button at `button` has its top left (`showUnderneathOf`).
    pub fn popup_point(button: Bounds<Pixels>, cx: &App) -> Point<Pixels> {
        crate::popup_window::underneath(button, SMALL_INSETS.0 + MARGIN.0, cx)
    }

    /// As a cell of a form.
    pub fn cell(self, window: &Window, cx: &App) -> crate::form_layout::Cell {
        let (width, height) = self.size(window, cx);
        let padding =
            crate::form_layout::Padding { top: SMALL_INSETS.1, left: SMALL_INSETS.0, bottom: SMALL_INSETS.1, right: SMALL_INSETS.0 };
        let baseline = Self::baseline(height, cx);
        crate::form_layout::Cell::new(self, width, height, padding, Some(baseline))
    }

    /// The same with the panel around it that the action's component is (`createCustomComponent`), which has no gaps above and below.
    pub fn action_cell(self, window: &Window, cx: &App) -> crate::form_layout::Cell {
        let (width, height) = self.size(window, cx);
        let element = div().px(px(PANEL_INSET)).child(self);
        let mut cell = crate::form_layout::Cell::new(element, width + 2. * PANEL_INSET, height, Default::default(), None);
        cell.is_panel = true;
        cell
    }

    fn metrics(cx: &App) -> FontMetrics {
        FontMetrics::new(&cx.theme().ui_font_family, Self::font_size(cx), gpui::FontWeight::NORMAL, cx)
    }

    fn baseline(height: f32, cx: &App) -> i32 {
        Self::metrics(cx).label_baseline(SMALL_INSETS.1 as i32, (height - 2. * SMALL_INSETS.1) as i32)
    }
}

/// `ComboBoxButtonUI.paintArrow`.
fn arrow(enabled: bool, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let color = match enabled {
        true => theme.color_or("ComboBox.ArrowButton.iconColor", 0x9A9DA1),
        false => theme.color_or("ComboBox.ArrowButton.disabledIconColor", 0x5A5D63),
    };
    let paint = move |bounds: Bounds<Pixels>, _: (), window: &mut Window, cx: &mut App| {
        let (x, y) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
        let triangle = [Segment::Move(x + 3.5, y + 6.), Segment::Line(x + 12.5, y + 6.), Segment::Line(x + 8., y + 11.), Segment::Close];
        crate::java2d::fill_even_odd(&triangle, color, bounds, window, cx);
    };
    gpui::canvas(|_, _, _| {}, paint).size(px(ICON))
}

impl RenderOnce for ComboBoxButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ((width, height), text_left) = (self.size(window, cx), self.text_left());
        let focus = take_focus(&self.id, self.focus.clone(), self.enabled, window, cx);
        let focused = focus.as_ref().is_some_and(|focus| focus.is_focused(window)) && window.is_window_active();
        let theme = cx.theme();
        let text_color = match self.enabled {
            true => theme.color_or("Button.foreground", 0xD1D3D9),
            false => theme.color_or("Button.disabledText", 0x4C4F56),
        };
        let fill =
            theme.color_chain(&["ComboBoxButton.background", "Button.darcula.smallComboButtonBackground", "Panel.background"], 0x191A1C);
        let border = match self.enabled {
            true => theme.color_or("Button.startBorderColor", 0x40434A),
            false => theme.color_or("Button.disabledBorderColor", 0x33353B),
        };
        let metrics = Self::metrics(cx);
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let icon_top = SMALL_INSETS.1 + ((height - 2. * SMALL_INSETS.1 - ICON) / 2.).floor();
        let icon_left = SMALL_INSETS.0 + MARGIN.0;
        let bounds = Rc::new(Cell::new(Bounds::default()));
        let measured = bounds.clone();
        let opens = self.opens.clone().filter(|opens| opens.get()).map(|opens| (opens, self.on_open.clone()));
        let part = |x: f32, y: f32| div().absolute().left(px(x)).top(px(y));
        let button = div()
            .id(self.id)
            .relative()
            .flex_none()
            .w(px(width))
            .h(px(height))
            .child(
                gpui::canvas(
                    move |bounds, window, cx| {
                        measured.set(bounds);
                        if let Some((_, open)) = opens.filter(|(opens, _)| opens.take()) {
                            window.defer(cx, move |window, cx| open(bounds, window, cx));
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(small_body(Some(fill), border, focused, cx))
            .children(self.icon.map(|icon| part(icon_left, icon_top).child(icon.disabled(!self.enabled))))
            .child(
                div()
                    .absolute()
                    .left(px(text_left))
                    .top(metrics.top_for_baseline(Self::baseline(height, cx)))
                    .line_height(metrics.line_height())
                    .font(font)
                    .text_size(Self::font_size(cx))
                    .text_color(text_color)
                    .whitespace_nowrap()
                    .child(self.text),
            )
            .child(part(width - ICON - SMALL_INSETS.0 - MARGIN.1, ((height - ICON) / 2.).floor()).child(arrow(self.enabled, cx)));
        let Some(focus) = focus else { return button };
        // It opens on a press (`performClickOnMousePress`), and by Space. It takes the focus first, which the popup gives back.
        let (pressed, clicked) = (self.on_open.clone(), self.on_open);
        let (place, own) = (bounds.clone(), focus.clone());
        let button = with_focus(button, focus, None).on_mouse_down(MouseButton::Left, move |_, window, cx| {
            window.focus(&own, cx);
            pressed(place.get(), window, cx)
        });
        let press: crate::button::SharedClick = Rc::new(move |event, window, cx| {
            if event.is_keyboard() {
                clicked(bounds.get(), window, cx)
            }
        });
        let by_enter = press.clone();
        let button = crate::popup_window::opens_popup(button.on_click(move |event, window, cx| press(event, window, cx)));
        crate::button::enter_presses(button, by_enter)
    }
}
