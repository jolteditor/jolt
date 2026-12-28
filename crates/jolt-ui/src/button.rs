// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaButtonUI.java
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaButtonPainter.java
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaButtonBorder.kt

//! A push button (`DarculaButtonUI`): three pixels of focus room around a body with an
//! arc of 8, at least 72 wide. A regular button is an outline; the default button is filled; a
//! disabled one has a dimmer outline and text. An enabled button takes the focus, as a `JButton`
//! does: Tab reaches it, a press focuses it (`BasicButtonListener`), Space presses it (the
//! `Button.focusInputMap` of the base look and feel), and it shows the focus ring while its
//! window is active.

use gpui::{
    App, ClickEvent, ElementId, FocusHandle, InteractiveElement, IntoElement, MouseButton, ParentElement, RenderOnce, SharedString,
    StatefulInteractiveElement as _, Styled, Window, div, px,
};

use crate::text_metrics::{clip_string, java_string_width};
use crate::{ActiveTheme, FontMetrics, Theme};

/// The focus room around the body (`DarculaButtonPainter.getBorderInsets`).
pub const INSETS: f32 = 3.;
/// `Button.minimumSize`'s width plus the insets.
pub const MIN_WIDTH: f32 = 78.;
/// A small button's insets at its sides, and at its top and bottom (`DarculaButtonPainter.getBorderInsets`).
pub(crate) const SMALL_INSETS: (f32, f32) = (2., 1.);

/// A button's height: `Button.minimumSize`'s with the focus room.
pub fn height(cx: &App) -> f32 {
    f32::from(cx.theme().size("Button.minimumSize", crate::Size::new(72, 24)).height) + 2. * INSETS
}

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// The colors of a Got It tooltip's button.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GotItButton {
    #[default]
    Usual,
    /// Filled in one color, on the usual background (`gotItButton.contrast.only.button`).
    ContrastButton,
    /// That of a tooltip on a contrasting background (`gotItButton.contrast`).
    Contrast,
}

#[derive(IntoElement)]
pub struct Button {
    /// Shown with the unported mark (`unported`): it doesn't work yet.
    unported: bool,
    id: ElementId,
    label: SharedString,
    /// The letter of the text that presses it with Alt (`crate::mnemonic`).
    mnemonic: Option<usize>,
    /// An icon in place of the text, in a square button (`FixedSizeButton`).
    icon: Option<SharedString>,
    /// A raster icon (an `ImageIcon`) centered in a regular button, already in its enabled or
    /// disabled look.
    image: Option<std::sync::Arc<gpui::RenderImage>>,
    /// A width the button grows to, as a preferred size set on it.
    min_width: f32,
    /// As wide as it is tall (`FixedSizeButton`).
    square: bool,
    /// A width set on the button (`setPreferredSize`), smaller than its least too.
    fixed_width: Option<f32>,
    /// A height a layout gave it (`setBounds`).
    laid_out_height: Option<f32>,
    default: bool,
    enabled: bool,
    /// Colors set on the button (`JButton.backgroundColor`, `JButton.borderColor` and
    /// `JButton.textColor`), in place of the theme's.
    custom: Option<Colors>,
    on_click: Option<ClickHandler>,
    /// The focus handle, when its owner focuses the button itself (`requestFocus`,
    /// `getPreferredFocusedComponent`); else the button keeps one of its own.
    focus: Option<FocusHandle>,
    /// Whether the button takes the focus (`setFocusable`).
    focusable: bool,
    /// Whether it is a small one (`DarculaButtonUI.isSmallVariant`).
    small: bool,
    /// Whether it is a Got It tooltip's (`DarculaButtonUI.isGotItButton`).
    got_it: bool,
}

impl Button {
    /// Marks the control as shown but not working yet (`crate::unported`).
    pub fn unported(mut self) -> Self {
        self.unported = true;
        self
    }

    /// `label` may have a mnemonic in it (`crate::mnemonic::MNEMONIC`).
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        let (label, mnemonic) = crate::mnemonic::split(label.into());
        Self {
            id: id.into(),
            label,
            mnemonic,
            icon: None,
            image: None,
            min_width: 0.,
            square: false,
            fixed_width: None,
            laid_out_height: None,
            default: false,
            enabled: true,
            custom: None,
            on_click: None,
            unported: false,
            focus: None,
            focusable: true,
            small: false,
            got_it: false,
        }
    }

    /// `ActionToolbar.smallVariant`: with hardly any room around its body, where the focus shows.
    pub fn small(mut self) -> Self {
        self.small = true;
        self
    }

    /// A Got It tooltip's button (`gotItButton`): without room around its body, and looking the same with the focus.
    pub fn got_it(mut self, look: GotItButton, cx: &App) -> Self {
        let theme = cx.theme();
        let color = |key, usual, default| theme.color_opt(key).unwrap_or_else(|| theme.color_or(usual, default));
        let text = color("GotItTooltip.Button.foreground", "Button.foreground", 0x000000);
        self.got_it = true;
        if look != GotItButton::Usual {
            // `JBUI.CurrentTheme.GotItTooltip.buttonBackgroundContrast`, `buttonBackgroundContrastOnlyButton` and
            // `buttonForegroundContrast`.
            let usual = if theme.is_dark() { 0x0250B0 } else { 0x0D5CBD };
            let fill = match look {
                GotItButton::Contrast => theme.color_or("Tooltip.Learning.spanBackground", usual),
                _ => color("GotItTooltip.Button.contrastBackground", "Tooltip.Learning.spanBackground", usual),
            };
            return self.colors(fill, fill, theme.color_or("Tooltip.Learning.spanForeground", 0xF5F5F5));
        }
        let fill = color("GotItTooltip.Button.startBackground", "Button.startBackground", 0xFFFFFF);
        self.colors(fill, color("GotItTooltip.Button.startBorderColor", "Button.startBorderColor", 0xC4C4C4), text)
    }

    /// The size of [`Self::got_it`]'s button.
    pub fn got_it_size(label: &str, window: &impl crate::text_metrics::TextSource, cx: &App) -> (f32, f32) {
        (Self::width(label, window, cx) - 2. * INSETS, height(cx) - 2. * INSETS)
    }

    /// Takes the focus through `handle`, which its owner can focus (`requestFocus`).
    pub fn focus_handle(mut self, handle: FocusHandle) -> Self {
        self.focus = Some(handle);
        self
    }

    /// Whether the button takes the focus (`setFocusable`); it does by default.
    pub fn focusable(mut self, focusable: bool) -> Self {
        self.focusable = focusable;
        self
    }

    /// A browse button (`FixedSizeButton`): its `General.Ellipsis` icon is painted as the text
    /// "..." (`DarculaButtonUI.paintContents`).
    pub fn browse(id: impl Into<ElementId>) -> Self {
        Self { square: true, ..Self::new(id, "...") }
    }

    /// A square button with an icon (`FixedSizeButton`).
    pub fn icon(id: impl Into<ElementId>, icon: impl Into<SharedString>) -> Self {
        Self { icon: Some(icon.into()), ..Self::new(id, "") }
    }

    /// A raster icon centered in the body (`setIcon` with an `ImageIcon`), 16 pixels square.
    pub fn image(mut self, image: Option<std::sync::Arc<gpui::RenderImage>>) -> Self {
        self.image = image;
        self
    }

    /// The dialog's default button (`DEFAULT_ACTION`), filled.
    pub fn default_button(mut self, default: bool) -> Self {
        self.default = default;
        self
    }

    /// Exactly `width` wide (`setPreferredSize`), as microba's square month buttons are.
    pub fn fixed_width(mut self, width: f32) -> Self {
        self.fixed_width = Some(width);
        self
    }

    /// As tall as its layout has room for (`setBounds`), as beside a field of that height.
    pub fn laid_out_height(mut self, height: f32) -> Self {
        self.laid_out_height = Some(height);
        self
    }

    /// At least `width` wide (`setPreferredSize` on a wider button).
    pub fn min_width(mut self, width: f32) -> Self {
        self.min_width = width;
        self
    }

    /// Paints the body in `background` within a `border` ring and the text in `foreground`, as the
    /// client properties `DarculaButtonUI` and `DarculaButtonPainter` read (`JButton.backgroundColor`,
    /// `JButton.borderColor`, `JButton.textColor`).
    pub fn colors(mut self, background: gpui::Hsla, border: gpui::Hsla, foreground: gpui::Hsla) -> Self {
        self.custom = Some(Colors { border, fill: Some(background), text: foreground });
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }

    /// `DarculaButtonUI.getPreferredSize`: 14 pixels each side of the text, at least 78.
    pub fn width(label: &str, window: &impl crate::text_metrics::TextSource, cx: &App) -> f32 {
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let label = crate::mnemonic::without_marker(label);
        Self::width_around(f32::from(java_string_width(&label, &font, theme.ui_font_size, window)))
    }

    /// The same for a text of that width.
    pub(crate) fn width_around(text: f32) -> f32 {
        (14. * 2. + text + 2. * INSETS).max(MIN_WIDTH)
    }
}

#[derive(Clone, Copy)]
struct Colors {
    border: gpui::Hsla,
    fill: Option<gpui::Hsla>,
    text: gpui::Hsla,
}

fn colors(theme: &Theme, default: bool, enabled: bool) -> Colors {
    if !enabled {
        return Colors {
            border: theme.color_or("Button.disabledBorderColor", 0x33353B),
            fill: None,
            text: theme.color_or("Button.disabledText", 0x4C4F56),
        };
    }
    if default {
        Colors {
            border: theme.color_or("Button.default.startBorderColor", 0x3871E1),
            fill: Some(theme.color_or("Button.default.startBackground", 0x3871E1)),
            text: theme.color_or("Button.default.foreground", 0xFFFFFF),
        }
    } else {
        Colors {
            border: theme.color_or("Button.startBorderColor", 0x40434A),
            // Transparent in Islands Dark, white in the light themes (from IntelliJ Light's).
            fill: theme.color_opt("Button.startBackground"),
            text: theme.color_or("Button.foreground", 0xD1D3D9),
        }
    }
}

impl Button {
    fn render_inner(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = take_focus(&self.id, self.focus.clone(), self.focusable && self.enabled, window, cx);
        let got_it = self.got_it.then(|| Self::got_it_size(&self.label, window, cx));
        let height = self.laid_out_height.or(got_it.map(|size| size.1)).unwrap_or_else(|| self::height(cx));
        let width = match self.fixed_width.or(got_it.map(|size| size.0)) {
            Some(width) => width,
            None if self.icon.is_some() || self.square => self::height(cx),
            None => Self::width(&self.label, window, cx).max(self.min_width),
        };
        let theme = cx.theme();
        let colors = match self.custom {
            Some(custom) if self.enabled => custom,
            _ => colors(theme, self.default, self.enabled),
        };
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let size = theme.ui_font_size;
        let metrics = FontMetrics::new(&theme.ui_font_family, size, gpui::FontWeight::NORMAL, cx);
        let (inset_x, inset_y) = match (self.got_it, self.small) {
            (true, _) => (0., 0.),
            (false, true) => SMALL_INSETS,
            (false, false) => (INSETS, INSETS),
        };
        let body_width = width - 2. * inset_x;
        // A text that doesn't fit is shortened, but only once it takes the whole body: the padding beside
        // it (`HORIZONTAL_PADDING`) is a part of the preferred size alone.
        let label: SharedString = match self.fixed_width {
            Some(_) => clip_string(&self.label, body_width, &font, size, window).into(),
            None => self.label.clone(),
        };
        let text_width = f32::from(java_string_width(&label, &font, size, window));
        // `BasicButtonUI` lays the text out centered in the body (3 in from the sides), halving each
        // width as an int.
        let text_x = inset_x + ((body_width as i32) / 2 - (text_width as i32) / 2) as f32;
        // ...and its height the same way (`layoutCompoundLabel`).
        let body_height = (height - 2. * inset_y) as i32;
        let baseline = metrics.label_baseline(inset_y as i32, body_height);

        let ring = focus_ring(focus.as_ref(), self.default, window, cx);
        let border = match ring {
            Some((true, ..)) if self.custom.is_none() => cx.theme().color_or("Button.default.focusedBorderColor", 0x537699),
            _ => colors.border,
        };
        let body = if self.small {
            vec![small_body(colors.fill, colors.border, ring.is_some(), cx)]
        } else if self.got_it {
            vec![got_it_body(colors.fill, colors.border, cx)]
        } else {
            body_layers(body_width, height - 2. * INSETS, colors.fill, border, ring, cx)
        };
        // `DarculaButtonUI.paintDisabledText` leaves it out.
        let underline = self.mnemonic.filter(|_| self.enabled).and_then(|index| {
            crate::mnemonic::button_line(&label, index, (text_x, baseline as f32), (&font, size, colors.text), window, cx)
        });
        let mut button = div()
            .id(self.id.clone())
            .relative()
            .flex_none()
            .w(px(width))
            .h(px(height))
            .children(body)
            .children(underline)
            .children(self.icon.clone().map(|icon| {
                // `BasicButtonUI` centers the icon in the body.
                let left = INSETS + ((body_width as i32 - 16) / 2) as f32;
                let top = INSETS + ((body_height - 16) / 2) as f32;
                div().absolute().left(px(left)).top(px(top)).child(crate::icon(icon).disabled(!self.enabled))
            }))
            .children(self.image.clone().map(|image| {
                // `BasicButtonUI` centers the icon in the body, halving each size as an int.
                let left = INSETS + ((body_width as i32) / 2 - 16 / 2) as f32;
                let top = INSETS + ((body_height - 16) / 2) as f32;
                gpui::img(gpui::ImageSource::Render(image)).absolute().left(px(left)).top(px(top)).w(px(16.)).h(px(16.))
            }))
            .child(
                div()
                    .absolute()
                    .left(px(text_x))
                    .top(metrics.top_for_baseline(baseline))
                    .h(metrics.line_height())
                    .line_height(metrics.line_height())
                    .font(font)
                    .text_size(size)
                    .text_color(colors.text)
                    .whitespace_nowrap()
                    .child(label),
            );
        let press: Option<SharedClick> = self.on_click.filter(|_| self.enabled).map(std::rc::Rc::from);
        button = press_with_letter(button, &self.id, (&self.label, self.mnemonic), focus.as_ref(), press.clone(), window, cx);
        button = match focus {
            Some(focus) => with_focus(button, focus, None),
            None if self.enabled => button.on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default()),
            None => button,
        };
        match press {
            Some(press) => clicked(button, press),
            None => button,
        }
    }
}

/// The focus handle of an enabled, focusable button: the one its owner gave it, else one kept for
/// it by its id. None when it doesn't take the focus (a disabled component isn't accepted by
/// the focus traversal policy).
pub(crate) fn take_focus(
    id: &ElementId,
    given: Option<FocusHandle>,
    takes: bool,
    window: &mut Window,
    cx: &mut App,
) -> Option<FocusHandle> {
    let focus = match given {
        Some(handle) => handle.tab_stop(true),
        None => window.use_keyed_state(id.clone(), cx, |_, cx| cx.focus_handle().tab_stop(true)).read(cx).clone(),
    };
    if !takes && focus.is_focused(window) {
        // `Component.disable`: one disabled while it has the focus passes it on to the next one (the
        // last frame still has it in the traversal order), so that the window's keys go on working.
        window.focus_next(cx);
        // What rendered before this one shows the focus from the next frame.
        window.on_next_frame(|window, _| window.refresh());
    }
    takes.then_some(focus)
}

/// The ring a focused button shows (Swing has no focus owner in an inactive window), as
/// `DarculaButtonPainter.paintBorder` with the New UI's `DarculaButtonBorder` paints it: whether it
/// is the default button's, its arc and its color. A regular button has `paintComponentBorder`
/// with `Outline.focus` on its body (`Component.arc`) in place of its outline; the default one
/// keeps its outline, in `Button.default.focusedBorderColor`, inside `paintOutlineBorder`'s ring
/// (`Outline.defaultButton`, `Button.arc`) a pixel in from its bounds.
fn focus_ring(focus: Option<&FocusHandle>, default: bool, window: &Window, cx: &App) -> Option<(bool, f32, gpui::Hsla)> {
    let focused = focus.is_some_and(|focus| focus.is_focused(window)) && window.is_window_active();
    let theme = cx.theme();
    focused.then(|| {
        if default {
            (true, theme.int("Button.arc", 6) as f32, theme.color_or("Button.default.focusColor", 0x43688C))
        } else {
            (false, theme.int("Component.arc", 5) as f32, theme.color_or("Component.focusColor", 0x3871E1))
        }
    })
}

/// The body's layers, `width` wide in the focus room, in the order Swing paints them: the fill
/// (`DarculaButtonUI.paintContents`, a `RoundRectangle2D` of `Button.arc` inside the focus room),
/// the focus ring, then the outline (`DarculaButtonPainter.paintBorder`: [`darcula::button_outline`]
/// a pixel in from the bounds). A regular button's focus ring replaces its outline.
fn body_layers(
    width: f32,
    height: f32,
    fill: Option<gpui::Hsla>,
    border: gpui::Hsla,
    ring: Option<(bool, f32, gpui::Hsla)>,
    cx: &App,
) -> Vec<gpui::AnyElement> {
    let mut layers = Vec::new();
    let arc = cx.theme().int("Button.arc", 6) as f32;
    if let Some(fill) = fill {
        let body = div().absolute().left(px(INSETS)).top(px(INSETS)).w(px(width)).h(px(height)).rounded(px(arc / 2.));
        layers.push(body.bg(fill).into_any_element());
    }
    if let Some((default, arc, color)) = ring {
        layers.push(ring_canvas(default, arc, color).into_any_element());
    }
    if !matches!(ring, Some((false, ..))) {
        let outline = gpui::canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                let (x, y) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
                let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                let path = crate::darcula::button_outline(x + 1., y + 1., w - 2., h - 2., arc, crate::darcula::BW);
                crate::java2d::fill_even_odd(&path, border, bounds, window, cx);
            },
        )
        .absolute()
        .size_full();
        layers.push(outline.into_any_element());
    }
    layers
}

/// A small button's body (`DarculaButtonUI.paint`), and its outline a pixel in from the bounds, for which a ring 2 pixels wide
/// on the bounds stands in while it is focused (`DarculaButtonPainter.paintBorder`).
pub(crate) fn small_body(fill: Option<gpui::Hsla>, border: gpui::Hsla, focused: bool, cx: &App) -> gpui::AnyElement {
    let arc = cx.theme().int("Button.arc", 6) as f32;
    let focus = cx.theme().color_or("Component.focusColor", 0x3871E1);
    let paint = move |bounds: gpui::Bounds<gpui::Pixels>, _: (), window: &mut Window, cx: &mut App| {
        let rectangle = |inset_x: f32, inset_y: f32, arc: f32| {
            let bounds = bounds.map(f32::from);
            let (width, height) = (bounds.size.width - 2. * inset_x, bounds.size.height - 2. * inset_y);
            crate::java2d::round_rectangle(bounds.origin.x + inset_x, bounds.origin.y + inset_y, width, height, arc, arc)
        };
        let ring = |inset: f32, width: f32, arc: f32| {
            let mut ring = rectangle(inset, inset, arc);
            ring.extend(rectangle(inset + width, inset + width, arc - 1.));
            ring
        };
        if let Some(fill) = fill {
            crate::java2d::fill_even_odd(&rectangle(SMALL_INSETS.0, SMALL_INSETS.1, arc), fill, bounds, window, cx);
        }
        let (outline, color) = if focused { (ring(0., 2., arc + 1.), focus) } else { (ring(1., 1., arc), border) };
        crate::java2d::fill_even_odd(&outline, color, bounds, window, cx);
    };
    gpui::canvas(|_, _, _| {}, paint).absolute().size_full().into_any_element()
}

/// A Got It button's body, on its bounds, and its outline, whose inside is as round as its outside (`DarculaButtonUI.paintDecorations`,
/// `DarculaButtonPainter.paintBorder`).
fn got_it_body(fill: Option<gpui::Hsla>, border: gpui::Hsla, cx: &App) -> gpui::AnyElement {
    let arc = cx.theme().int("Button.arc", 6) as f32;
    let paint = move |bounds: gpui::Bounds<gpui::Pixels>, _: (), window: &mut Window, cx: &mut App| {
        let area = bounds.map(f32::from);
        let rectangle = |inset: f32| {
            let (width, height) = (area.size.width - 2. * inset, area.size.height - 2. * inset);
            crate::java2d::round_rectangle(area.origin.x + inset, area.origin.y + inset, width, height, arc, arc)
        };
        if let Some(fill) = fill {
            crate::java2d::fill_even_odd(&rectangle(0.), fill, bounds, window, cx);
        }
        let outline = [rectangle(0.), rectangle(crate::darcula::LW)].concat();
        crate::java2d::fill_even_odd(&outline, border, bounds, window, cx);
    };
    gpui::canvas(|_, _, _| {}, paint).absolute().size_full().into_any_element()
}

/// Paints [`focus_ring`]'s ring across the button's bounds.
fn ring_canvas(default: bool, arc: f32, color: gpui::Hsla) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            use crate::darcula;
            let (x, y) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
            let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            let path = if default {
                darcula::do_paint(x + 1., y + 1., w - 2., h - 2., arc, darcula::BW)
            } else {
                darcula::component_border(x + INSETS, y + INSETS, w - 2. * INSETS, h - 2. * INSETS, true, darcula::BW, arc)
            };
            crate::java2d::fill_even_odd(&path, color, bounds, window, cx);
        },
    )
    .absolute()
    .size_full()
}

pub(crate) type SharedClick = std::rc::Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
type SharedArrow = std::rc::Rc<dyn Fn(gpui::Bounds<gpui::Pixels>, &mut Window, &mut App)>;

pub type DownHandler = Box<dyn Fn(&mut Window, &mut App) + 'static>;

/// A focusable button's handling: it holds the focus; a press focuses it
/// (`BasicButtonListener.mousePressed`); Space presses it (gpui's keyboard click), but Enter
/// doesn't: Enter is the dialog's (its default button, `JRootPane`'s binding), and a binding that
/// takes it has had it by the time the button sees it. `on_down` handles Down
/// (`BasicOptionButtonUI`'s show popup shortcut).
pub fn with_focus(button: gpui::Stateful<gpui::Div>, focus: FocusHandle, on_down: Option<DownHandler>) -> gpui::Stateful<gpui::Div> {
    let pressed = focus.clone();
    with_keys(crate::press::left_focuses(button), &focus, on_down).on_mouse_down(MouseButton::Left, move |_, window, cx| {
        if !window.default_prevented() {
            window.prevent_default();
            window.focus(&pressed, cx);
        }
    })
}

/// A button's keys while it has the focus: Space presses it and Enter doesn't.
pub(crate) fn with_keys(button: gpui::Stateful<gpui::Div>, focus: &FocusHandle, on_down: Option<DownHandler>) -> gpui::Stateful<gpui::Div> {
    button.track_focus(focus).capture_key_down(move |event, window, cx| {
        if event.keystroke.modifiers.modified() {
            return;
        }
        match event.keystroke.key.as_str() {
            "enter" => window.prevent_default(),
            "down" => {
                if let Some(on_down) = &on_down {
                    on_down(window, cx);
                    cx.stop_propagation();
                }
            }
            _ => {}
        }
    })
}

/// A check box, radio button or switch has the arrow keys go through its group (`JToggleButton`'s `Next` and `Previous`); alone, it
/// takes them for nothing.
pub(crate) fn takes_arrows<E: InteractiveElement>(button: E) -> E {
    button.on_key_down(|event, _, cx| {
        if !event.keystroke.modifiers.modified() && matches!(event.keystroke.key.as_str(), "up" | "down" | "left" | "right") {
            cx.stop_propagation();
        }
    })
}

/// Gives a button its mnemonic, if its text has one.
fn press_with_letter(
    button: gpui::Stateful<gpui::Div>,
    id: &ElementId,
    text: (&str, Option<usize>),
    focus: Option<&FocusHandle>,
    press: Option<SharedClick>,
    window: &mut Window,
    cx: &mut App,
) -> gpui::Stateful<gpui::Div> {
    let press =
        press.map(|press| -> crate::mnemonic::Press { std::rc::Rc::new(move |window, cx| press(&ClickEvent::default(), window, cx)) });
    crate::mnemonic::install(button, id, text, focus, press, window, cx)
}

/// What a button does, with the mouse and by its keys.
fn clicked(button: gpui::Stateful<gpui::Div>, handler: SharedClick) -> gpui::Stateful<gpui::Div> {
    let press = handler.clone();
    enter_presses(button.on_click(move |event, window, cx| handler(event, window, cx)), press)
}

/// `DialogWrapper.installEnterHook`: on Windows and Linux Enter in a dialog presses the button that has the focus rather than the
/// default one.
pub(crate) fn enter_presses(button: gpui::Stateful<gpui::Div>, press: SharedClick) -> gpui::Stateful<gpui::Div> {
    if cfg!(target_os = "macos") {
        return button;
    }
    button.on_action(move |_: &crate::dialog::ConfirmDialog, window, cx| press(&ClickEvent::default(), window, cx))
}

/// `DarculaButtonUI.HELP_BUTTON_DIAMETER`.
const HELP_DIAMETER: f32 = 22.;
/// The help button's size: its circle inside the button insets (`getDarculaButtonSize`).
pub const HELP_SIZE: f32 = HELP_DIAMETER + 2. * INSETS;

/// The help button (`JButton.buttonType = help`): a 22 pixel circle with the help icon, in 28 pixels. Focused, its outline takes
/// the focus's color and has a ring around it.
#[derive(IntoElement)]
pub struct HelpButton {
    id: ElementId,
    tooltip: Option<crate::help_tooltip::HelpTooltip>,
    on_click: Option<ClickHandler>,
}

impl HelpButton {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self { id: id.into(), tooltip: None, on_click: None }
    }

    pub fn tooltip(mut self, tooltip: crate::help_tooltip::HelpTooltip) -> Self {
        self.tooltip = Some(tooltip);
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for HelpButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = take_focus(&self.id, None, true, window, cx);
        let ring = focus_ring(focus.as_ref(), false, window, cx).map(|(.., color)| color);
        let theme = cx.theme();
        let fill = theme.color_opt("Button.startBackground");
        let border = match ring {
            // `JBUI.CurrentTheme.Button.focusBorderColor`.
            Some(_) => theme.color_or("Button.focusedBorderColor", 0x466D94),
            None => theme.color_or("Button.startBorderColor", 0x40434A),
        };
        let circle = gpui::canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                use crate::darcula::{BW, LW};
                use crate::java2d::{ellipse, fill_even_odd};
                let (x, y) = (f32::from(bounds.origin.x) + INSETS, f32::from(bounds.origin.y) + INSETS);
                let circle = |out: f32| {
                    let size = HELP_DIAMETER + 2. * out;
                    ellipse(x - out, y - out, size, size)
                };
                if let Some(fill) = fill {
                    fill_even_odd(&circle(0.), fill, bounds, window, cx);
                }
                // `DarculaUIUtil.paintFocusOval`.
                if let Some(ring) = ring {
                    fill_even_odd(&[circle(BW + LW), circle(0.)].concat(), ring, bounds, window, cx);
                }
                // The outline, a pixel wide, is centered on the circle's edge.
                fill_even_odd(&[circle(0.5), circle(-0.5)].concat(), border, bounds, window, cx);
            },
        );
        let mut button = div()
            .id(self.id.clone())
            .relative()
            .flex_none()
            .size(px(HELP_SIZE))
            .child(circle.absolute().size_full())
            .child(div().absolute().left(px(6.)).top(px(6.)).child(crate::icon("expui/general/help.svg")));
        if let Some(focus) = focus {
            button = with_focus(button, focus, None);
        }
        if let Some(handler) = self.on_click {
            button = clicked(button, std::rc::Rc::from(handler));
        }
        match self.tooltip {
            Some(tooltip) => tooltip.install_on(button, (self.id, "tooltip"), window, cx).into_any_element(),
            None => button.into_any_element(),
        }
    }
}

type ArrowHandler = Box<dyn Fn(gpui::Bounds<gpui::Pixels>, &mut Window, &mut App) + 'static>;

/// A button with more actions behind an arrow (`JBOptionButton` with `DarculaOptionButtonUI`): one
/// button's body across the main part and the arrow, a line between them, and the arrow's chevron.
/// The main part performs the action; the arrow shows the options, given its bounds.
#[derive(IntoElement)]
pub struct OptionButton {
    id: ElementId,
    label: SharedString,
    mnemonic: Option<usize>,
    default: bool,
    enabled: bool,
    on_click: Option<ClickHandler>,
    on_arrow: Option<ArrowHandler>,
    /// As [`Button`]'s: the focus handle its owner focuses, if it has one.
    focus: Option<FocusHandle>,
    /// `optionTooltipText`, of both of its parts.
    tooltip: Option<SharedString>,
    main_tooltip: Option<SharedString>,
    /// Where the arrow is, told as it draws.
    arrow_place: std::rc::Rc<std::cell::Cell<gpui::Bounds<gpui::Pixels>>>,
    /// See [`Self::main_width`].
    main_width: Option<f32>,
    /// As [`Button`]'s.
    laid_out_height: Option<f32>,
    focusable: bool,
}

/// How an option button's list looks and where it is, as far as the button's owner can change that.
#[derive(Clone, Copy, Debug)]
pub struct OptionList {
    /// How far below the button it is (`showPopupYOffset`), or above it.
    pub below: f32,
    /// `popupBackgroundColor`, in place of the button's.
    pub background: Option<gpui::Hsla>,
    /// Lines between the options (`addSeparator`).
    pub separators: bool,
    /// Whether the first option is chosen as it opens (`selectFirstItem`).
    pub chooses_first: bool,
}

impl Default for OptionList {
    fn default() -> Self {
        Self { below: 6., background: None, separators: true, chooses_first: true }
    }
}

impl OptionList {
    /// Where it shows (`BasicOptionButtonUI.showPopup`) for a button `width` wide, given its arrow's bounds, and the list's look: under
    /// the button, from its left plus the popup's offset (`showPopupXOffset`: 3 and the popup border's width), at least as wide as the
    /// button less its insets, or above it where it doesn't fit below (`showPopupAboveLocation`).
    pub fn place(
        &self,
        width: f32,
        arrow: gpui::Bounds<gpui::Pixels>,
        cx: &App,
    ) -> (gpui::Point<gpui::Pixels>, crate::list_popup::ListStyle) {
        const SHOW_POPUP_X_OFFSET: f32 = 3. + 1.;
        let left = arrow.right() - px(width);
        let mut style = crate::list_popup::ListStyle::option_button(width - 2. * INSETS, cx);
        style.above = Some(f32::from(arrow.top()) - self.below);
        style.background = self.background.or(style.background);
        style.nothing_chosen = !self.chooses_first;
        (gpui::point(left + px(SHOW_POPUP_X_OFFSET), arrow.bottom() + px(self.below)), style)
    }

    /// The options as the list's entries (`createActionMapping`).
    pub fn entries(&self, options: impl IntoIterator<Item = crate::list_popup::ListItem>) -> Vec<crate::list_popup::ListEntry> {
        use crate::list_popup::ListEntry;
        let line = |index: usize| (index > 0 && self.separators).then_some(ListEntry::Separator);
        options.into_iter().enumerate().flat_map(|(index, item)| line(index).into_iter().chain([ListEntry::Item(item)])).collect()
    }
}

impl OptionButton {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        let (label, mnemonic) = crate::mnemonic::split(label.into());
        Self {
            id: id.into(),
            label,
            mnemonic,
            default: false,
            enabled: true,
            on_click: None,
            on_arrow: None,
            focus: None,
            tooltip: None,
            main_tooltip: None,
            arrow_place: Default::default(),
            main_width: None,
            laid_out_height: None,
            focusable: true,
        }
    }

    /// The part left of the arrow is `width` wide, whatever its text is (`setPreferredSize`); one that doesn't fit is shortened.
    pub fn main_width(mut self, width: f32) -> Self {
        self.main_width = Some(width);
        self
    }

    pub fn tooltip(mut self, tooltip: Option<SharedString>) -> Self {
        self.tooltip = tooltip;
        self
    }

    /// The tooltip of the part left of the arrow, over the button's (`BasicOptionButtonUI.updateTooltip`).
    pub fn main_tooltip(mut self, tooltip: Option<SharedString>) -> Self {
        self.main_tooltip = tooltip;
        self
    }

    /// The tooltip of one in a dialog, which names the shortcut that opens the options there (`JBOptionButton.getDefaultTooltip`,
    /// [`crate::dialog::ShowOptions`]).
    pub fn default_tooltip(cx: &App) -> Option<SharedString> {
        let shortcut = crate::keymap_text::shortcut_text(&[(false, true, true, false, "enter")]);
        crate::popup_menu::ActionTexts::message("messages.UIBundle", "option.button.tooltip.shortcut.text", &[&shortcut], cx)
    }

    /// Keeps the arrow's bounds in `place`, for its owner to open the options from the keyboard.
    pub fn arrow_place(mut self, place: std::rc::Rc<std::cell::Cell<gpui::Bounds<gpui::Pixels>>>) -> Self {
        self.arrow_place = place;
        self
    }

    /// Takes the focus through `handle`, which its owner can focus (`requestFocus`).
    pub fn focus_handle(mut self, handle: FocusHandle) -> Self {
        self.focus = Some(handle);
        self
    }

    pub fn default_button(mut self, default: bool) -> Self {
        self.default = default;
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }

    pub fn on_arrow(mut self, handler: impl Fn(gpui::Bounds<gpui::Pixels>, &mut Window, &mut App) + 'static) -> Self {
        self.on_arrow = Some(Box::new(handler));
        self
    }

    /// The arrow part's width (`arrowButtonPreferredSize`): `Component.arrowAreaWidth` and the
    /// right inset.
    fn arrow_width(cx: &App) -> f32 {
        cx.theme().int("Component.arrowAreaWidth", 28) as f32 + INSETS
    }

    /// The width around a part left of the arrow that is `main` wide ([`Self::main_width`]).
    pub fn width_around_main(main: f32, cx: &App) -> f32 {
        main + Self::arrow_width(cx)
    }

    /// The preferred width: the main button's and the arrow's.
    pub fn width(label: &str, window: &impl crate::text_metrics::TextSource, cx: &App) -> f32 {
        Button::width(label, window, cx) + Self::arrow_width(cx)
    }

    /// Whether the button takes the focus (`setFocusable`).
    pub fn focusable(mut self, focusable: bool) -> Self {
        self.focusable = focusable;
        self
    }

    /// As tall as its layout has room for ([`Button::laid_out_height`]).
    pub fn laid_out_height(mut self, height: f32) -> Self {
        self.laid_out_height = Some(height);
        self
    }

    /// Where its options show, given the arrow's bounds, and the list's look ([`OptionList::place`]).
    pub fn list_place(
        label: &str,
        arrow: gpui::Bounds<gpui::Pixels>,
        window: &Window,
        cx: &App,
    ) -> (gpui::Point<gpui::Pixels>, crate::list_popup::ListStyle) {
        OptionList::default().place(Self::width(label, window, cx), arrow, cx)
    }

    /// The options as the list's entries, with a separator between them.
    pub fn list_entries(options: impl IntoIterator<Item = crate::list_popup::ListItem>) -> Vec<crate::list_popup::ListEntry> {
        OptionList::default().entries(options)
    }
}

/// `DarculaUIUtil.BW` and `LW`, which the separator and the arrow's area keep from the edges.
const FOCUS_WIDTH: f32 = 2.;
const LINE_WIDTH: f32 = 1.;

impl RenderOnce for OptionButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = take_focus(&self.id, self.focus.clone(), self.focusable && self.enabled, window, cx);
        let height = self.laid_out_height.unwrap_or_else(|| self::height(cx));
        let main_width = self.main_width.unwrap_or_else(|| Button::width(&self.label, window, cx));
        let arrow_width = Self::arrow_width(cx);
        let width = main_width + arrow_width;
        let theme = cx.theme();
        let colors = colors(theme, self.default, self.enabled);
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let size = theme.ui_font_size;
        let metrics = FontMetrics::new(&theme.ui_font_family, size, gpui::FontWeight::NORMAL, cx);
        let label: SharedString = match self.main_width {
            Some(width) => clip_string(&self.label, width - 2. * INSETS, &font, size, window).into(),
            None => self.label.clone(),
        };
        let text_width = f32::from(java_string_width(&label, &font, size, window));
        // The main part lays its text out as a button of its own.
        let text_x = INSETS + (((main_width - 2. * INSETS) as i32) / 2 - (text_width as i32) / 2) as f32;
        let baseline = metrics.label_baseline(INSETS as i32, (height - 2. * INSETS) as i32);
        // `separatorColor`: the default button's own, else the option button's or the border's.
        let separator = if self.default && self.enabled {
            theme.color_or("Button.Split.default.separatorColor", 0x83ACFC)
        } else {
            theme.exact_color("OptionButton.separatorColor").unwrap_or(colors.border)
        };
        // `paintSeparator`: the focus and line widths and 4 more in from the top and the bottom.
        let separator_inset = FOCUS_WIDTH + LINE_WIDTH + 4.;
        // `getArrowButtonRect`: the arrow's part less a pixel at the top, bottom and right, and the
        // focus width; the chevron centered in it, stroked over a default button.
        let arrow_x = main_width;
        let (rect_x, rect_y) = (arrow_x, 1. + FOCUS_WIDTH);
        let (rect_width, rect_height) = (arrow_width - 1. - FOCUS_WIDTH, height - 2. * (1. + FOCUS_WIDTH));
        let chevron = {
            let icon = crate::icon("expui/general/chevronDown.svg");
            if !self.enabled {
                icon.disabled(true)
            } else if self.default {
                icon.stroke(theme.color_or("Button.Split.default.iconColor", 0xFFFFFF))
            } else {
                icon
            }
        };
        // `DarculaOptionButtonUI` borders the option button with the main button's border, so it
        // shows a button's focus ring.
        let ring = focus_ring(focus.as_ref(), self.default, window, cx);
        let border = match ring {
            Some((true, ..)) => cx.theme().color_or("Button.default.focusedBorderColor", 0x537699),
            _ => colors.border,
        };
        let body = body_layers(width - 2. * INSETS, height - 2. * INSETS, colors.fill, border, ring, cx);
        let id = self.id;
        let mut main =
            div().id(gpui::ElementId::Name(format!("{id:?}-main").into())).absolute().left_0().top_0().w(px(main_width)).h(px(height));
        let mut arrow = div()
            .id(gpui::ElementId::Name(format!("{id:?}-arrow").into()))
            .absolute()
            .left(px(arrow_x))
            .top_0()
            .w(px(arrow_width))
            .h(px(height));
        // The keyboard presses the main part (Space) and opens the options (Down).
        let mut keyboard_click: Option<SharedClick> = None;
        let mut press: Option<SharedClick> = None;
        let mut on_down: Option<DownHandler> = None;
        if self.enabled {
            if let Some(handler) = self.on_click {
                let handler: SharedClick = std::rc::Rc::from(handler);
                let main_handler = handler.clone();
                main = main.on_click(move |event, window, cx| main_handler(event, window, cx));
                press = Some(handler.clone());
                keyboard_click = Some(std::rc::Rc::new(move |event, window, cx| {
                    if event.is_keyboard() {
                        handler(event, window, cx)
                    }
                }));
            }
            if let Some(handler) = self.on_arrow {
                let handler: SharedArrow = std::rc::Rc::from(handler);
                let bounds = self.arrow_place;
                let recorded = bounds.clone();
                let (down_bounds, down_handler) = (bounds.clone(), handler.clone());
                on_down = Some(Box::new(move |window, cx| down_handler(down_bounds.get(), window, cx)));
                arrow = arrow
                    .child(gpui::canvas(move |b, _, _| recorded.set(b), |_, _, _, _| {}).absolute().size_full())
                    // `createArrowButtonMouseListener`.
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| handler(bounds.get(), window, cx));
                arrow = crate::popup_window::opens_popup(arrow);
            }
        }
        // The parts aren't focusable, and the button itself gets no presses.
        let main_tooltip = self.main_tooltip.or_else(|| self.tooltip.clone());
        let parts = [(main, "main-tooltip", main_tooltip), (arrow, "arrow-tooltip", self.tooltip)].map(|(part, key, tooltip)| {
            let part = part.on_any_mouse_down(|_, window, _| window.prevent_default());
            match tooltip {
                Some(tooltip) => crate::help_tooltip::HelpTooltip::new(tooltip).install_on(part, (id.clone(), key), window, cx),
                None => part,
            }
        });
        let underline = self.mnemonic.filter(|_| self.enabled).and_then(|index| {
            crate::mnemonic::button_line(&self.label, index, (text_x, baseline as f32), (&font, size, colors.text), window, cx)
        });
        let mut button = div().id(id.clone()).relative().flex_none().w(px(width)).h(px(height));
        button = press_with_letter(button, &id, (&self.label, self.mnemonic), focus.as_ref(), press, window, cx);
        button = match focus {
            Some(focus) => with_focus(button, focus, on_down),
            None => button.on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default()),
        };
        if let Some(handler) = keyboard_click {
            button = clicked(button, handler);
        }
        button
            .children(body)
            .children(underline)
            .child(
                div()
                    .absolute()
                    .left(px(text_x))
                    .top(metrics.top_for_baseline(baseline))
                    .h(metrics.line_height())
                    .line_height(metrics.line_height())
                    .font(font)
                    .text_size(size)
                    .text_color(colors.text)
                    .whitespace_nowrap()
                    .child(label),
            )
            .child(
                div()
                    .absolute()
                    .left(px(main_width))
                    .top(px(separator_inset))
                    .w(px(LINE_WIDTH))
                    .h(px(height - 2. * separator_inset))
                    .bg(separator),
            )
            .child(
                div()
                    .absolute()
                    .left(px(rect_x + ((rect_width - 16.) / 2.).floor()))
                    .top(px(rect_y + ((rect_height - 16.) / 2.).floor()))
                    .child(chevron),
            )
            .children(parts)
    }
}

impl RenderOnce for Button {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let unported = self.unported;
        let element = self.render_inner(window, cx).into_any_element();
        crate::unported::wrap(element, unported)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::dialog::{CancelDialog, ConfirmDialog};
    use gpui::{Context, Entity, Render, TestAppContext, VisualTestContext};

    /// A field or a button with the focus in a dialog, and what was done last.
    pub struct Host {
        content: Box<dyn Fn(&Entity<Host>, &FocusHandle) -> gpui::AnyElement>,
        focus: FocusHandle,
        pub done: &'static str,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let content = (self.content)(&cx.entity(), &self.focus);
            div()
                .size_full()
                .key_context("Dialog")
                .on_action(cx.listener(|this, _: &ConfirmDialog, _, _| this.done = "OK"))
                .on_action(cx.listener(|this, _: &CancelDialog, _, _| this.done = "Cancel"))
                .child(content)
        }
    }

    pub fn shown(
        content: impl Fn(&Entity<Host>, &FocusHandle) -> gpui::AnyElement + 'static,
        cx: &mut TestAppContext,
    ) -> (Entity<Host>, VisualTestContext) {
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            cx.bind_keys([
                gpui::KeyBinding::new("enter", ConfirmDialog, Some("Dialog")),
                gpui::KeyBinding::new("escape", CancelDialog, Some("Dialog")),
            ]);
        });
        cx.add_window_view(|window, cx| {
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            Host { content: Box::new(content), focus, done: "" }
        })
    }

    #[gpui::test]
    fn an_option_button_opens_its_options_on_press(cx: &mut TestAppContext) {
        let content = |host: &Entity<Host>, focus: &FocusHandle| {
            let (clicked, opened) = (host.clone(), host.clone());
            let button = OptionButton::new("options", "Merge").focus_handle(focus.clone());
            let button = button.on_click(move |_, _, cx| clicked.update(cx, |host, _| host.done = "Merge"));
            button.on_arrow(move |_, _, cx| opened.update(cx, |host, _| host.done = "Options")).into_any_element()
        };
        let (host, mut cx) = shown(content, cx);
        let cx = &mut cx;
        let focused = |cx: &mut VisualTestContext| {
            let focus = host.read_with(cx, |host, _| host.focus.clone());
            cx.update(|window, _| focus.is_focused(window))
        };
        cx.update(|window, cx| window.blur(cx));
        let width = cx.update(|window, cx| OptionButton::width("Merge", window, cx));
        let arrow = gpui::point(px(width - 15.), px(15.));
        cx.simulate_mouse_down(arrow, MouseButton::Left, gpui::Modifiers::none());
        assert_eq!(host.read_with(cx, |host, _| host.done), "Options");
        cx.simulate_mouse_up(arrow, MouseButton::Left, gpui::Modifiers::none());
        cx.simulate_click(gpui::point(px(20.), px(15.)), gpui::Modifiers::none());
        assert_eq!(host.read_with(cx, |host, _| host.done), "Merge");
        assert!(!focused(cx));
    }

    #[gpui::test]
    fn enter_presses_the_focused_button_off_macos(cx: &mut TestAppContext) {
        let (host, mut cx) = shown(
            |host, focus| {
                let host = host.clone();
                let cancel = move |_: &ClickEvent, _: &mut Window, cx: &mut App| host.update(cx, |host, _| host.done = "Cancel");
                Button::new("cancel", "Cancel").focus_handle(focus.clone()).on_click(cancel).into_any_element()
            },
            cx,
        );
        let cx = &mut cx;
        cx.simulate_keystrokes("enter");
        assert_eq!(host.read_with(cx, |host, _| host.done), if cfg!(target_os = "macos") { "OK" } else { "Cancel" });
    }
}
