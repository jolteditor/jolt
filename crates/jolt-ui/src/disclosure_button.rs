// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ui/components/DisclosureButton.kt
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaDisclosureButtonUI.kt
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaDisclosureButtonBorder.kt

//! A wide button with an icon and a text at its left and an arrow at its right (`DisclosureButton`), as the start page has below each
//! other. In place of the arrow it can have a smaller button of its own, and after its text another icon.

use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, Bounds, ElementId, FocusHandle, Hsla, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels, Point,
    RenderOnce, SharedString, StatefulInteractiveElement as _, Styled as _, Window, canvas, div, point, px,
};

use crate::text_metrics::{clip_string, java_string_width};
use crate::{ActiveTheme as _, FontMetrics, darcula, icon, java2d};

/// `DarculaDisclosureButtonBorder.getBorderInsets`, where the focus ring goes.
const INSETS: f32 = 3.;
/// `DarculaDisclosureButtonUI.getMinimumSize`'s width.
const MIN_WIDTH: f32 = 72.;
const ICON: f32 = 16.;
/// `DisclosureButton.textRightIconGap`.
const TEXT_RIGHT_ICON_GAP: f32 = 8.;
/// `getAdditionalButtonBorder`, around the icon.
const ACTION_BORDER: f32 = 2.;
/// `getAdditionalButtonArc`.
const ACTION_ARC: f32 = 6.;
/// `AllIcons.Ide.Notification.Gear`, hovered too.
const ACTION_ICON: &str = "expui/general/moreVertical.svg";

/// Told where the button, or its action, is in the window.
type OnClick = Rc<dyn Fn(&Bounds<Pixels>, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct DisclosureButton {
    id: SharedString,
    text: SharedString,
    icon: Option<SharedString>,
    right_icon: Option<SharedString>,
    arrow_icon: Option<SharedString>,
    icon_text_gap: f32,
    margins: (f32, f32),
    height: f32,
    /// Without a background of its own at rest.
    plain: bool,
    background: Option<Hsla>,
    width: Option<f32>,
    focus: Option<FocusHandle>,
    on_click: Option<OnClick>,
    on_action: Option<OnClick>,
}

/// What the mouse is over and holds.
#[derive(Clone, Copy, Default)]
struct Mouse {
    hovered: bool,
    pressed: bool,
}

impl DisclosureButton {
    pub fn new(id: impl Into<SharedString>, text: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            icon: None,
            right_icon: None,
            arrow_icon: Some("expui/general/chevronRight.svg".into()),
            icon_text_gap: 12.,
            margins: (14., 12.),
            height: 34.,
            plain: false,
            background: None,
            width: None,
            focus: None,
            on_click: None,
            on_action: None,
        }
    }

    /// A lower one that has a background only under the mouse (`createSmallButton`).
    pub fn small(id: impl Into<SharedString>, text: impl Into<SharedString>) -> Self {
        Self { icon_text_gap: 7., margins: (9., 9.), height: 28., plain: true, ..Self::new(id, text) }
    }

    /// In front of the text.
    pub fn icon(mut self, icon: impl Into<SharedString>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    /// After the text (`rightIcon`).
    pub fn right_icon(mut self, icon: impl Into<SharedString>) -> Self {
        self.right_icon = Some(icon.into());
        self
    }

    pub fn without_arrow(mut self) -> Self {
        self.arrow_icon = None;
        self
    }

    /// In place of the theme's (`buttonBackground`).
    pub fn background(mut self, color: Hsla) -> Self {
        self.background = Some(color);
        self
    }

    /// As wide as its layout has it, in place of the preferred width.
    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    pub fn focus_handle(mut self, focus: FocusHandle) -> Self {
        self.focus = Some(focus);
        self
    }

    /// Told where the button is.
    pub fn on_click(mut self, clicked: impl Fn(&Bounds<Pixels>, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(clicked));
        self
    }

    /// A smaller button in place of the arrow, told where that is (`additionalAction`).
    pub fn on_action(mut self, clicked: impl Fn(&Bounds<Pixels>, &mut Window, &mut App) + 'static) -> Self {
        self.on_action = Some(Rc::new(clicked));
        self
    }

    /// Where a popup of the button's opens: to its right, level with its background (`getBestPopupPosition`).
    pub fn popup_position(button: &Bounds<Pixels>) -> Point<Pixels> {
        button.top_right() + point(px(4.), px(INSETS))
    }

    /// `getExtraIconsSize`'s width.
    fn extra_width(&self) -> f32 {
        let right = if self.right_icon.is_some() { TEXT_RIGHT_ICON_GAP + ICON } else { 0. };
        let end = match (&self.on_action, &self.arrow_icon) {
            (Some(_), _) => self.icon_text_gap + ICON + 2. * ACTION_BORDER,
            (None, Some(_)) => self.icon_text_gap + ICON,
            (None, None) => 0.,
        };
        right + end
    }

    /// `getPreferredSize`, which has the insets twice across: the basic button's size has them already.
    pub fn preferred_size(&self, window: &Window, cx: &App) -> (f32, f32) {
        let theme = cx.theme();
        let text: f32 = java_string_width(&self.text, &crate::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size, window).into();
        let icon = if self.icon.is_some() { ICON + self.icon_text_gap } else { 0. };
        let content = icon + text + 2. * INSETS + self.extra_width() + self.margins.0 + self.margins.1;
        (content.max(MIN_WIDTH) + 2. * INSETS, self.height + 2. * INSETS)
    }
}

impl RenderOnce for DisclosureButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (preferred, height) = self.preferred_size(window, cx);
        let width = self.width.unwrap_or(preferred);
        let extra = self.extra_width();
        let id = ElementId::from(self.id.clone());
        let focus = crate::button::take_focus(&id, self.focus, true, window, cx);
        // Swing has no focus owner in an inactive window.
        let focused = focus.as_ref().is_some_and(|focus| focus.is_focused(window)) && window.is_window_active();
        let mouse = window.use_keyed_state(SharedString::from(format!("{}-mouse", self.id)), cx, |_, _| Mouse::default());
        let Mouse { hovered, pressed } = *mouse.read(cx);

        let theme = cx.theme();
        let color = |key: &str| theme.color_opt(key);
        let arc = theme.int("DisclosureButton.arc", 16) as f32;
        // `paintBackground`.
        let background = self.background.or_else(|| color("DisclosureButton.defaultBackground").filter(|_| !self.plain));
        let pressed_overlay = color("DisclosureButton.pressedOverlay");
        let overlay = match (hovered, pressed) {
            (true, true) => pressed_overlay,
            (true, false) => color("DisclosureButton.hoverOverlay"),
            (false, _) => None,
        };
        let ring = focused.then(|| theme.color_or("Component.focusColor", 0x3871E1));
        let painter = canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                let (x, y) = (f32::from(bounds.origin.x) + INSETS, f32::from(bounds.origin.y) + INSETS);
                let (w, h) = (f32::from(bounds.size.width) - 2. * INSETS, f32::from(bounds.size.height) - 2. * INSETS);
                for color in [background, overlay].into_iter().flatten() {
                    java2d::fill_even_odd(&java2d::round_rectangle(x, y, w, h, arc, arc), color, bounds, window, cx);
                }
                if let Some(color) = ring {
                    let border = darcula::component_border(x, y, w, h, true, darcula::BW, arc);
                    java2d::fill_even_odd(&border, color, bounds, window, cx);
                }
            },
        );

        // `BasicButtonUI.layout`: the icon and the text at the left, each in the middle of the height.
        let middle = |size: f32| ((height - size) / 2.).trunc();
        let at = |x: f32, y: f32| div().absolute().left(px(x)).top(px(y));
        let mut content = Vec::new();
        let mut x = INSETS + self.margins.0;
        if let Some(name) = self.icon {
            content.push(at(x, middle(ICON)).child(icon(name)));
            x += ICON + self.icon_text_gap;
        }
        // `paintText`.
        let (font, size) = (crate::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size);
        let room = width - x - extra - self.margins.1;
        let text = clip_string(&self.text, room, &font, size, window);
        let text_width = f32::from(java_string_width(&text, &font, size, window));
        let metrics = FontMetrics::new(&font.family, size, font.weight, cx);
        content.push(
            at(x, 0.)
                .top(metrics.top_for_baseline(metrics.label_baseline(INSETS as i32, (height - 2. * INSETS) as i32)))
                .line_height(metrics.line_height())
                .whitespace_nowrap()
                .font(font)
                .text_size(size)
                .text_color(theme.color_or("Button.foreground", 0xD1D3D9))
                .child(text),
        );
        if let Some(name) = self.right_icon {
            content.push(at(x + room.min(text_width) + TEXT_RIGHT_ICON_GAP, middle(ICON)).child(icon(name)));
        }
        let end = width - INSETS - self.margins.1;
        if let Some(name) = self.arrow_icon.filter(|_| self.on_action.is_none()) {
            content.push(at(end - ICON, middle(ICON)).child(icon(name)));
        }

        let state = mouse.clone();
        // The hover is tracked on an inner element: a tooltip takes the button's own.
        let inner = div().id(SharedString::from(format!("{}-hover", self.id))).relative().size_full();
        let inner = inner.child(painter.absolute().size_full()).children(content).on_hover(move |over: &bool, _, cx| {
            state.update(cx, |mouse, cx| {
                mouse.hovered = *over;
                cx.notify();
            })
        });

        let place = Rc::new(Cell::new(Bounds::default()));
        let recorded = place.clone();
        let whole = div().id(id).relative().flex_none().w(px(width)).h(px(height)).child(inner);
        let whole = whole.child(canvas(move |bounds, _, _| recorded.set(bounds), |_, _, _, _| {}).absolute().size_full());
        let whole = match focus {
            Some(focus) => crate::button::with_focus(whole, focus, None),
            None => whole,
        };
        let press = |pressed: bool| {
            let mouse = mouse.clone();
            move |cx: &mut App| {
                mouse.update(cx, |mouse, cx| {
                    mouse.pressed = pressed;
                    cx.notify();
                })
            }
        };
        let (down, up, out) = (press(true), press(false), press(false));
        whole
            .on_mouse_down(MouseButton::Left, move |_, _, cx| down(cx))
            .on_mouse_up(MouseButton::Left, move |_, _, cx| up(cx))
            .on_mouse_up_out(MouseButton::Left, move |_, _, cx| out(cx))
            .when_some(self.on_click, |whole, clicked| whole.on_click(move |_, window, cx| clicked(&place.get(), window, cx)))
            // `getAdditionalActionsButtonBounds`. It takes the press, so that the button around it isn't pressed or focused.
            .when_some(self.on_action, |whole, clicked| {
                let side = ICON + 2. * ACTION_BORDER;
                let place = Rc::new(Cell::new(Bounds::default()));
                let recorded = place.clone();
                let action = at(end - side, middle(side)).w(px(side)).h(px(side)).p(px(ACTION_BORDER)).rounded(px(ACTION_ARC / 2.));
                whole.child(
                    action
                        .id(SharedString::from(format!("{}-action", self.id)))
                        .when_some(pressed_overlay, |action, color| action.hover(move |style| style.bg(color)))
                        .child(icon(ACTION_ICON))
                        .child(canvas(move |bounds, _, _| recorded.set(bounds), |_, _, _, _| {}).absolute().top_0().left_0().size_full())
                        .on_mouse_down(MouseButton::Left, |_, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                        })
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            clicked(&place.get(), window, cx);
                        }),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, Modifiers, Render, TestAppContext, VisualTestContext};

    #[derive(Default)]
    struct Shown {
        clicks: Vec<&'static str>,
    }

    impl Render for Shown {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let told = |what: &'static str| {
                let shown = cx.entity();
                move |_: &Bounds<Pixels>, _: &mut Window, cx: &mut App| shown.update(cx, |shown, _| shown.clicks.push(what))
            };
            div().child(DisclosureButton::new("open", "Open").width(200.).on_click(told("button")).on_action(told("action")))
        }
    }

    #[gpui::test]
    fn the_button_and_its_action_are_pressed_apart(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (shown, mut cx) = cx.add_window_view(|_, _| Shown::default());
        let cx = &mut cx;
        let clicks = |cx: &mut VisualTestContext| shown.update(cx, |shown, _| std::mem::take(&mut shown.clicks));
        cx.simulate_click(point(px(60.), px(20.)), Modifiers::default());
        assert_eq!(clicks(cx), ["button"]);
        // In the middle of the 20 pixels before the margin of 12 and the insets of 3.
        cx.simulate_click(point(px(175.), px(20.)), Modifiers::default());
        assert_eq!(clicks(cx), ["action"]);
        cx.simulate_keystrokes("space");
        let keystroke = gpui::Keystroke::parse("space").expect("a key");
        cx.simulate_event(gpui::KeyUpEvent { keystroke });
        assert_eq!(clicks(cx), ["button"], "the press focused it");
    }
}
