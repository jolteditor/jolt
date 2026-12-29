// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/openapi/actionSystem/impl/ActionButtonWithText.java.

//! A toolbar button with a text (`ActionButtonWithText`), which can have an icon beside it, and an arrow if it opens something.

use std::rc::Rc;

use gpui::{
    App, Bounds, ClickEvent, Edges, ElementId, Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, RenderOnce,
    SharedString, StatefulInteractiveElement, Styled, Window, canvas, div, point, px, size,
};

use crate::action_button::{BoundsHandler, ClickHandler, bounds_handler_for, click_handler_for};
use crate::action_toolbar::{BUTTON_INSET_X, BUTTON_INSET_Y, MINIMUM_BUTTON_SIZE};
use crate::current_theme::action_button;
use crate::help_tooltip::HelpTooltip;
use crate::press::action_press;
use crate::text_metrics::{clip_string_by, integer_string_width};
use crate::{ActiveTheme, FontMetrics, Theme, icon};

/// Between an icon and the text.
const ICON_TEXT_SPACE: i32 = 2;
/// Between the text and the arrow.
const TEXT_ARROW_SPACE: i32 = 2;
/// `getMargins`, at both sides.
const BUTTONS_GAP: f32 = 4.;
/// `AllIcons.General.LinkDropTriangle`.
const DOWN_ARROW: &str = "expui/general/chevronDown.svg";
const ICON: i32 = 16;

/// Where the text and its icon are in a button that is wider than they are (`setHorizontalTextAlignment`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextAlignment {
    Left,
    #[default]
    Center,
    Right,
}

#[derive(IntoElement, Clone)]
pub struct ActionButtonWithText {
    id: ElementId,
    text: SharedString,
    icon: Option<SharedString>,
    icon_after: bool,
    arrow: bool,
    alignment: TextAlignment,
    selected: bool,
    disabled: bool,
    /// The character `setDisplayedMnemonicIndex` underlines.
    mnemonic: Option<usize>,
    help: Option<HelpTooltip>,
    font_size: Option<Pixels>,
    foreground: Option<Hsla>,
    border: Edges<f32>,
    margins: Edges<f32>,
    width: Option<f32>,
    on_click: Option<ClickHandler>,
    on_click_bounds: Option<BoundsHandler>,
    on_hover: Option<crate::action_button::HoverHandler>,
}

impl ActionButtonWithText {
    pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
        let edges = |x: f32, y: f32| Edges { top: y, right: x, bottom: y, left: x };
        Self {
            id: id.into(),
            text: text.into(),
            icon: None,
            icon_after: false,
            arrow: false,
            alignment: TextAlignment::default(),
            selected: false,
            disabled: false,
            mnemonic: None,
            help: None,
            font_size: None,
            foreground: None,
            // `ActionToolbarImpl.getActionButtonBorder`.
            border: edges(BUTTON_INSET_X, BUTTON_INSET_Y),
            margins: edges(BUTTONS_GAP, 0.),
            width: None,
            on_click: None,
            on_click_bounds: None,
            on_hover: None,
        }
    }

    /// One of 16 by 16 before the text.
    pub fn icon(mut self, icon: impl Into<SharedString>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    /// The icon goes after the text (`setHorizontalTextPosition`).
    pub fn icon_after(mut self) -> Self {
        self.icon_after = true;
        self
    }

    /// An arrow at the end, as it opens something (`shallPaintDownArrow`).
    pub fn arrow(mut self) -> Self {
        self.arrow = true;
        self
    }

    pub fn alignment(mut self, alignment: TextAlignment) -> Self {
        self.alignment = alignment;
        self
    }

    /// A toggle that is on.
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn mnemonic(mut self, index: usize) -> Self {
        self.mnemonic = Some(index);
        self
    }

    /// The action's description, shown as a tooltip.
    pub fn description(self, description: impl Into<SharedString>) -> Self {
        self.help(HelpTooltip::new("").description(description))
    }

    pub fn help(mut self, help: HelpTooltip) -> Self {
        self.help = Some(help);
        self
    }

    /// `USE_SMALL_FONT_IN_TOOLBAR`.
    pub fn small(self, theme: &Theme) -> Self {
        // `JBUI.Fonts.toolbarSmallComboBoxFont`: a label's font of 11 where that is 13.
        self.font_size(theme.ui_font_size * 11. / 13.)
    }

    pub fn font_size(mut self, size: Pixels) -> Self {
        self.font_size = Some(size);
        self
    }

    pub fn foreground(mut self, color: Hsla) -> Self {
        self.foreground = Some(color);
        self
    }

    /// The room around the look, that of a toolbar's buttons unless set.
    pub fn border(mut self, border: Edges<f32>) -> Self {
        self.border = border;
        self
    }

    /// The room in the look around the text and icon.
    pub fn margins(mut self, margins: Edges<f32>) -> Self {
        self.margins = margins;
        self
    }

    /// How wide the button is, instead of as wide as it needs. A text without the room for it is cut.
    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }

    /// A click given the button's bounds in the window, for a popup underneath it.
    pub fn on_click_bounds(mut self, handler: impl Fn(&Bounds<Pixels>, &mut Window, &mut App) + 'static) -> Self {
        self.on_click_bounds = Some(Rc::new(handler));
        self
    }

    /// Told as the mouse comes over the button and leaves it (`mouseEntered`, `mouseExited`).
    pub fn on_hover(mut self, handler: impl Fn(&bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_hover = Some(Rc::new(handler));
        self
    }

    /// The button in another window than its owner's, as [`crate::ActionButton::for_owner`] has it.
    pub(crate) fn for_owner(mut self, owner: gpui::AnyWindowHandle, shift: gpui::Point<Pixels>) -> Self {
        self.on_click = self.on_click.map(|handler| click_handler_for(owner, handler));
        self.on_click_bounds = self.on_click_bounds.map(|handler| bounds_handler_for(owner, shift, handler));
        self
    }

    /// `getPreferredSize`: at least a toolbar button's.
    pub fn preferred_size(&self, window: &Window, cx: &App) -> (f32, f32) {
        let text = Text::new(self, window, cx);
        let label = Label::new(text.width(&self.text, window), text.metrics.height, self.icon.is_some(), self.icon_after);
        let arrow = if self.arrow { ICON + TEXT_ARROW_SPACE } else { 0 };
        let (border, margins) = (&self.border, &self.margins);
        let (across, down) = (border.left + border.right, border.top + border.bottom);
        let width = (label.width + arrow) as f32 + across + margins.left + margins.right;
        let height = label.height as f32 + down + margins.top + margins.bottom;
        (width.max(MINIMUM_BUTTON_SIZE + across), height.max(MINIMUM_BUTTON_SIZE + down))
    }

    /// Where its parts go in a button of this size, and the text as it has room for (`paintComponent`).
    fn place(&self, (width, height): (f32, f32), text: &Text, window: &Window) -> (Places, String) {
        let (border, margins) = (&self.border, &self.margins);
        let (left, top) = (border.left + margins.left, border.top + margins.top);
        let view = (width - left - border.right - margins.right, height - top - border.bottom - margins.bottom);
        let icon = if self.icon.is_some() { ICON + ICON_TEXT_SPACE } else { 0 };
        let shown = clip_string_by(&self.text, view.0 - icon as f32, &|shown| text.width(shown, window) as f32);
        let label = Label::new(text.width(&shown, window), text.metrics.height, self.icon.is_some(), self.icon_after);
        let mut places = label.places((view.0 as i32, view.1 as i32), self.alignment);
        let shift = match (self.arrow, self.alignment) {
            (false, _) | (_, TextAlignment::Left) => 0,
            (true, TextAlignment::Center) => ICON / 2 - 2,
            (true, TextAlignment::Right) => ICON,
        };
        places.icon.0 += left as i32 - shift;
        places.icon.1 += top as i32;
        places.text.0 += left as i32 - shift;
        places.text.1 += top as i32;
        (places, shown)
    }
}

/// How a button's text is measured.
struct Text {
    font: gpui::Font,
    size: Pixels,
    metrics: FontMetrics,
}

impl Text {
    fn new(button: &ActionButtonWithText, _: &Window, cx: &App) -> Self {
        let theme = cx.theme();
        let size = button.font_size.unwrap_or(theme.ui_font_size);
        let metrics = FontMetrics::new(&theme.ui_font_family, size, gpui::FontWeight::NORMAL, cx);
        Self { font: crate::fonts::ui_font(&theme.ui_font_family), size, metrics }
    }

    fn width(&self, text: &str, window: &Window) -> i32 {
        f32::from(integer_string_width(text, &self.font, self.size, window)) as i32
    }
}

/// A text with an icon beside it, each in the middle of the higher one, and where they start in it.
struct Label {
    width: i32,
    height: i32,
    icon: (i32, i32),
    text: (i32, i32),
}

/// Where the icon and the text start.
#[derive(Debug, PartialEq)]
struct Places {
    icon: (i32, i32),
    text: (i32, i32),
}

impl Label {
    fn new(width: i32, height: i32, has_icon: bool, icon_after: bool) -> Self {
        if !has_icon {
            return Self { width, height, icon: (0, 0), text: (0, 0) };
        }
        let text_top = ICON / 2 - height / 2;
        let top = text_top.min(0);
        let (icon_left, text_left) = if icon_after { (width + ICON_TEXT_SPACE, 0) } else { (0, ICON + ICON_TEXT_SPACE) };
        let (width, height) = (width + ICON_TEXT_SPACE + ICON, ICON.max(text_top + height) - top);
        Self { width, height, icon: (icon_left, -top), text: (text_left, text_top - top) }
    }

    /// In a view of this size: the middles, each rounded down, lie on each other.
    fn places(&self, (width, height): (i32, i32), alignment: TextAlignment) -> Places {
        let left = match alignment {
            TextAlignment::Left => 0,
            TextAlignment::Center => width / 2 - self.width / 2,
            TextAlignment::Right => width - self.width,
        };
        let top = height / 2 - self.height / 2;
        let at = |(x, y): (i32, i32)| (left + x, top + y);
        Places { icon: at(self.icon), text: at(self.text) }
    }
}

impl RenderOnce for ActionButtonWithText {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let text = Text::new(&self, window, cx);
        let preferred = self.preferred_size(window, cx);
        let (width, height) = (self.width.unwrap_or(preferred.0), preferred.1);
        let (places, shown) = self.place((width, height), &text, window);
        let theme = cx.theme();
        let foreground = match (self.disabled, self.foreground) {
            // `NamedColorUtil.getInactiveTextColor`.
            (true, _) => theme.color_or("Component.infoForeground", if theme.is_dark() { 0x787878 } else { 0x999999 }),
            (false, Some(color)) => color,
            (false, None) => theme.color_or("Label.foreground", 0xD1D3D9),
        };
        let group = SharedString::from(format!("action-button-text-{}", self.id));
        let (hover, pressed) = (action_button::hover_background(theme), action_button::pressed_background(theme));
        let radius = action_button::radius(theme);
        // `UISettings.setupAntialiasing`, which it does itself.
        let font = crate::fonts::painter_font(&theme.ui_font_family);
        let mut button = div().id(self.id.clone()).group(group.clone()).relative().flex_none().w(px(width)).h(px(height)).overflow_hidden();
        button = button.children(self.on_hover.map(crate::action_button::hover_area));
        if let Some(help) = self.help {
            button = help.install_on(button, self.id.clone(), window, cx);
        }
        let border = self.border.map(|edge| px(*edge));
        let mut look = div().id(SharedString::from(format!("{group}-look"))).absolute();
        look = look.left(border.left).right(border.right).top(border.top).bottom(border.bottom).rounded(radius);
        if self.selected {
            look = look.bg(pressed);
        }
        if !self.disabled {
            let (pressable, state) = action_press(button, &self.id, window, cx);
            button = pressable;
            if !self.selected {
                look = state.paint(look, group, hover, pressed);
            }
        }
        // The icon's end or the text's, whichever is last.
        let icon_end = if self.icon.is_some() { places.icon.0 + ICON } else { 0 };
        let at = |(x, y): (i32, i32)| div().absolute().left(px(x as f32)).top(px(y as f32));
        let (text_left, text_top) = places.text;
        let text_width = text.width(&shown, window);
        let underline = self.mnemonic.and_then(|index| crate::mnemonic::underline(&shown, index, &text.font, text.size, window));
        let metrics = &text.metrics;
        button = button
            .child(look)
            .children(self.icon.map(|path| at(places.icon).child(icon(path).disabled(self.disabled))))
            .child(
                div()
                    .absolute()
                    .left(px(text_left as f32))
                    .top(px(text_top as f32) + metrics.top_for_baseline(metrics.ascent))
                    .line_height(metrics.line_height())
                    .whitespace_nowrap()
                    .font(font)
                    .text_size(text.size)
                    .text_color(foreground)
                    .child(SharedString::from(shown)),
            )
            .children(underline.map(|(x, width)| {
                at((text_left, text_top + metrics.ascent + 1)).left(px(text_left as f32 + x)).w(px(width)).h(px(1.)).bg(foreground)
            }));
        if self.arrow {
            let place = ((text_left + text_width).max(icon_end) + TEXT_ARROW_SPACE, text_top + (metrics.height - ICON) / 2 + 1);
            button = button.child(at(place).child(icon(DOWN_ARROW).disabled(self.disabled)));
        }
        if self.disabled {
            return button;
        }
        if self.on_click.is_some() || self.on_click_bounds.is_some() {
            let bounds = Rc::new(std::cell::Cell::new(Bounds::new(point(px(0.), px(0.)), size(px(0.), px(0.)))));
            let painted = bounds.clone();
            let area = canvas(move |area, _, _| painted.set(area), |_, _, _, _| {}).absolute().top_0().left_0().size_full();
            let (click, click_bounds) = (self.on_click, self.on_click_bounds);
            button = button.child(area).on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default());
            button = button.on_click(move |event, window, cx| {
                if crate::press::skips(event) {
                    return;
                }
                if let Some(click) = &click {
                    click(event, window, cx);
                }
                if let Some(click) = &click_bounds {
                    click(&bounds.get(), window, cx);
                }
            });
        }
        if self.arrow { crate::popup_window::opens_popup(button) } else { button }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use gpui::{Context, Modifiers, Render, TestAppContext};

    use super::*;

    const SETTINGS: &str = "expui/general/settings.svg";

    struct Shown(ActionButtonWithText);

    impl Render for Shown {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }

    /// Against a plain "Preview" (62 by 24 in a toolbar with the real font), as in the running IDE.
    #[gpui::test]
    fn a_button_is_as_wide_as_its_parts(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (_, mut cx) = cx.add_window_view(|_, _| Shown(ActionButtonWithText::new("shown", "")));
        cx.update(|window, cx| {
            let button = || ActionButtonWithText::new("sized", "Preview");
            let plain = button().preferred_size(window, cx).0;
            let sizes = [
                (button(), (0., 24.)),
                (button().icon(SETTINGS), (18., 24.)),
                (button().icon(SETTINGS).icon_after(), (18., 24.)),
                (button().arrow(), (18., 24.)),
                (button().icon(SETTINGS).arrow(), (36., 24.)),
                (button().icon(SETTINGS).border(Default::default()), (14., 22.)),
                (button().icon(SETTINGS).arrow().border(Default::default()), (32., 22.)),
            ];
            for (button, (more, height)) in sizes {
                assert_eq!(button.preferred_size(window, cx), (plain + more, height), "{:?} {}", button.icon, button.arrow);
            }
            assert_eq!(ActionButtonWithText::new("least", "").preferred_size(window, cx), (26., 24.));
        });
    }

    #[test]
    fn the_parts_go_where_the_alignment_says() {
        let label = |icon_after| Label::new(50, 16, true, icon_after);
        let places = |icon, text| Places { icon: (icon, 3), text: (text, 3) };
        assert_eq!(label(false).places((152, 22), TextAlignment::Left), places(0, 18));
        assert_eq!(label(false).places((152, 22), TextAlignment::Center), places(42, 60));
        assert_eq!(label(false).places((152, 22), TextAlignment::Right), places(84, 102));
        assert_eq!(label(true).places((68, 22), TextAlignment::Center), places(52, 0));
    }

    #[gpui::test]
    fn a_disabled_button_does_nothing(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let pressed = Rc::new(Cell::new(None));
        let done = pressed.clone();
        let button = ActionButtonWithText::new("pressed", "Preview").arrow().on_click_bounds(move |bounds, _, _| done.set(Some(*bounds)));
        let (shown, mut cx) = cx.add_window_view(|_, _| Shown(button.clone().disabled(true)));
        let cx = &mut cx;
        cx.simulate_click(point(px(20.), px(10.)), Modifiers::none());
        assert_eq!(pressed.get(), None);
        shown.update(cx, |shown, cx| {
            shown.0 = button;
            cx.notify();
        });
        cx.run_until_parked_with_frame();
        cx.simulate_click(point(px(20.), px(10.)), Modifiers::none());
        assert_eq!(pressed.get().map(|bounds| (bounds.origin, bounds.size.height)), Some((point(px(0.), px(0.)), px(24.))));
    }
}
