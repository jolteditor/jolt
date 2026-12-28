// Copyright 2000-2023 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/components/labels/LinkLabel.java
// - platform/platform-api/src/com/intellij/ui/components/ActionLink.kt
// - platform/platform-impl/src/com/intellij/ui/components/DefaultLinkButtonUI.kt (action links)
// - platform/platform-impl/src/com/intellij/ui/HoverHyperlinkLabel.java

//! A link (`LinkLabel`): a label in the link color that runs its action when clicked, with the
//! hand cursor over it and, while hovered, its text underlined a pixel below the baseline
//! (`getUnderlineShift`), from the text's left to a pixel past its right (`drawLine`).

use gpui::{
    App, ClickEvent, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels, RenderOnce, SharedString,
    StatefulInteractiveElement as _, Styled, Window, div, prelude::FluentBuilder as _, px,
};

use crate::text_metrics::java_string_width;
use crate::{ActiveTheme, FontMetrics};

type ClickHandler = std::rc::Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// The gap between the text and an icon after it (`DropDownLink`'s `iconTextGap`).
const ICON_GAP: f32 = 1.;
const ICON_SIZE: f32 = 16.;
/// `JLabel.getIconTextGap`.
const LABEL_ICON_GAP: f32 = 4.;

/// The top of an icon beside a text `text` high, in a label `height` high (`SwingUtilities.layoutCompoundLabel`): the text's
/// middle is at the icon's and the middle of both at the label's, each height halved to whole pixels.
fn icon_top(icon: i32, text: i32, height: i32) -> i32 {
    let text_top = icon / 2 - text / 2;
    let (top, bottom) = (text_top.min(0), icon.max(text_top + text));
    height / 2 - (bottom - top) / 2 - top
}

/// The room at an `ActionLink`'s left and right for its focus ring (`DefaultLinkButtonUI.focusInsets`).
pub const ACTION_FOCUS_INSET: f32 = 1.;
/// `ide.link.button.focus.round.arc`.
const FOCUS_ARC: f32 = 4.;

#[derive(IntoElement)]
pub struct LinkLabel {
    id: ElementId,
    text: SharedString,
    color: Option<Hsla>,
    font_size: Option<Pixels>,
    bold: bool,
    html: bool,
    action: bool,
    opens_popup: bool,
    disabled: bool,
    /// An icon after the text, the gap before it and how much lower than usual it is.
    icon_after: Option<(crate::Icon, f32, f32)>,
    /// How far below the baseline its line is, and the line's color without the mouse over the link and with it.
    underline: Option<(f32, Hsla, Hsla)>,
    /// The focus handle its owner focuses an action link with, and whether the link takes the focus.
    focus: Option<gpui::FocusHandle>,
    focusable: bool,
    /// How far around it (top, left, bottom, right) the mouse is over the link too.
    reach: (f32, f32, f32, f32),
    on_click: Option<ClickHandler>,
}

impl LinkLabel {
    pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            color: None,
            font_size: None,
            bold: false,
            html: false,
            action: false,
            opens_popup: false,
            disabled: false,
            icon_after: None,
            underline: None,
            focus: None,
            focusable: true,
            reach: (0., 0., 0., 0.),
            on_click: None,
        }
    }

    /// A plain blue label, which the mouse over it underlines (`HoverHyperlinkLabel`).
    pub fn blue(id: impl Into<ElementId>, text: impl Into<SharedString>, cx: &App) -> Self {
        // `PlatformColors.BLUE`.
        let blue = if cx.theme().is_dark() { 0x589DF6 } else { 0x0000FF };
        Self::new(id, text).html().color(gpui::Hsla::from(gpui::rgb(blue)))
    }

    /// The mouse this far around it (top, left, bottom, right) is over the link too, without the link taking more room.
    pub fn reach(mut self, reach: (f32, f32, f32, f32)) -> Self {
        self.reach = reach;
        self
    }

    /// The text's color, in place of the theme's link color (`getTextColor` overridden).
    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }

    /// An `ActionLink` with a font size of its own, as a toolbar gives it; its underline is as wide as its text
    /// (`DefaultLinkButtonUI`).
    pub fn font_size(mut self, size: Pixels) -> Self {
        self.font_size = Some(size);
        self
    }

    /// In bold, as wide as its text is then.
    pub fn bold(mut self) -> Self {
        self.bold = true;
        self
    }

    /// An `ActionLink`, a button that looks like a link: Tab goes to it and Space clicks it, but a press leaves the focus
    /// where it is. Its underline is as wide as its text, and [`ACTION_FOCUS_INSET`] goes at its sides
    /// (`DefaultLinkButtonUI`).
    pub fn action(mut self) -> Self {
        self.action = true;
        self
    }

    /// Down clicks an action link too (`DropDownLink`).
    pub fn opens_popup(mut self) -> Self {
        self.opens_popup = true;
        self
    }

    /// Gray, and without its action (`JBUI.CurrentTheme.Link.Foreground.DISABLED`).
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// A link in HTML text: its underline is a line drawn from the text's left to its right.
    pub fn html(mut self) -> Self {
        self.html = true;
        self
    }

    /// An icon after the text, as a drop-down link shows its chevron.
    pub fn icon_after(mut self, icon: impl Into<SharedString>) -> Self {
        self.icon_after = Some((crate::icon(icon), ICON_GAP, 0.));
        self
    }

    /// The chevron of the "More" of a notification or a banner, a pixel lower than [`Self::icon_after`]'s
    /// (`NotificationsManagerImpl.DropDownAction`).
    pub fn more_icon(mut self) -> Self {
        self.icon_after = Some((crate::icon("expui/general/chevronDown.svg"), ICON_GAP, 1.));
        self
    }

    /// An icon after the text, with a `JLabel`'s gap before it ([`Self::size_with_icon`]).
    pub fn icon(mut self, icon: crate::Icon) -> Self {
        self.icon_after = Some((icon, LABEL_ICON_GAP, 0.));
        self
    }

    /// Another underline (`getUnderlineShift`, `getUnderlineColor`): `shift` below the baseline, and with a color without the mouse
    /// over the link too.
    pub fn underline(mut self, shift: f32, usual: Hsla, hovered: Hsla) -> Self {
        self.underline = Some((shift, usual, hovered));
        self
    }

    /// Takes the focus of an action link through `handle`, which its owner can focus (`requestFocus`).
    pub fn focus_handle(mut self, handle: gpui::FocusHandle) -> Self {
        self.focus = Some(handle);
        self
    }

    /// Whether an action link takes the focus (`setFocusable`); it does by default.
    pub fn focusable(mut self, focusable: bool) -> Self {
        self.focusable = focusable;
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(std::rc::Rc::new(handler));
        self
    }

    /// The link's preferred size (`JLabel`'s): its text, and the icon after it, as tall as the
    /// font's height or the icon.
    pub fn size(text: &str, icon_after: bool, window: &Window, cx: &App) -> (f32, f32) {
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let width = f32::from(java_string_width(text, &font, theme.ui_font_size, window));
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        if icon_after { (width + ICON_GAP + ICON_SIZE, (metrics.height as f32).max(ICON_SIZE)) } else { (width, metrics.height as f32) }
    }

    /// The size with [`Self::icon`].
    pub fn size_with_icon(text: &str, window: &Window, cx: &App) -> (f32, f32) {
        let (width, height) = Self::size(text, true, window, cx);
        (width - ICON_GAP + LABEL_ICON_GAP, height)
    }
}

/// The line under a link in HTML text, a child of the link shown while the mouse is over the group that the link is: drawn from
/// the text's left to its right, `width` further, a pixel below the baseline.
fn html_underline(baseline: f32, width: f32, color: Hsla, window: &Window) -> impl FnOnce(SharedString) -> gpui::Div + use<> {
    let (at, size) = underline_rect(baseline, width, window);
    move |group| hover_line(group, (at.x.into(), at.y.into()), size.width.into(), color)
}

/// The parts of one link in HTML text, such as those on its lines: the mouse over any of them underlines them all
/// (`JBHtmlEditorKit.LinkUnderlineListener`).
#[derive(Clone, Default)]
pub(crate) struct WholeLink(std::rc::Rc<std::cell::RefCell<Vec<gpui::Hitbox>>>);

impl WholeLink {
    fn is_hovered(&self, window: &Window) -> bool {
        self.0.borrow().iter().any(|part| part.is_hovered(window))
    }

    /// The line under one of its parts, a child as large as that: from the text's left to its right, `width` further, a pixel below
    /// `baseline`.
    pub(crate) fn underline(&self, baseline: f32, width: f32, color: Hsla) -> impl IntoElement + use<> {
        self.part(Some((baseline, width, color)))
    }

    /// One of its parts that has no line of its own, such as an icon: a child as large as that.
    pub(crate) fn without_line(&self) -> impl IntoElement + use<> {
        self.part(None)
    }

    fn part(&self, line: Option<(f32, f32, Hsla)>) -> impl IntoElement + use<> {
        let (parts, link) = (self.0.clone(), self.clone());
        let add = move |bounds, window: &mut Window, _: &mut App| {
            parts.borrow_mut().push(window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal))
        };
        let paint = move |bounds: gpui::Bounds<Pixels>, (), window: &mut Window, _: &mut App| {
            let was_hovered = link.is_hovered(window);
            if let Some((baseline, width, color)) = line.filter(|_| was_hovered) {
                let (origin, size) = underline_rect(baseline, width, window);
                window.paint_quad(gpui::fill(gpui::Bounds::new(bounds.origin + origin, size), color));
            }
            let view = window.current_view();
            window.on_mouse_event(move |_: &gpui::MouseMoveEvent, phase, window, cx| {
                if phase == gpui::DispatchPhase::Capture && link.is_hovered(window) != was_hovered {
                    cx.notify(view);
                }
            });
        };
        gpui::canvas(add, paint).absolute().inset_0()
    }
}

/// Where the line under a link in HTML text is, from the text's left and the top that `baseline` is from.
fn underline_rect(baseline: f32, width: f32, window: &Window) -> (gpui::Point<Pixels>, gpui::Size<Pixels>) {
    // A drawn line covers its last pixel too, and above 1x it is centered on its coordinates.
    let shift = if crate::java2d::normalizes(window.scale_factor()) { 0. } else { 0.5 };
    (gpui::point(px(-shift), px(baseline + 1. - shift)), gpui::size(px(width + 1.), px(1.)))
}

/// The line that a link has with a shift of its own, `y` below the label's top, over the whole label: drawn with antialiasing, and only
/// where it is inside of the label. It shows while the mouse is over the link.
fn own_underline(group: SharedString, y: f32, width: f32, color: Hsla) -> gpui::Div {
    use crate::java2d::{Paint, Segment, Stroke, StrokeControl, paint_path};
    let paint = move |bounds: gpui::Bounds<Pixels>, _: (), window: &mut Window, cx: &mut App| {
        let (left, y) = (f32::from(bounds.left()), f32::from(bounds.top()) + y);
        // Half of the line's thickness at its ends (`BasicStroke.CAP_SQUARE`).
        let line = [Segment::Move(left - 0.5, y), Segment::Line(left + width + 0.5, y)];
        let paint = Paint { fill: None, stroke: Some(Stroke::new(color, 1.)), normalize: StrokeControl::Normalize };
        paint_path(&line, paint, bounds, window, cx);
    };
    let line = gpui::canvas(|_, _, _| {}, paint).size_full();
    div().absolute().left_0().top_0().size_full().opacity(0.).group_hover(group, |style| style.opacity(1.)).child(line)
}

fn hover_line(group: SharedString, (left, top): (f32, f32), width: f32, color: Hsla) -> gpui::Div {
    let line = div().absolute().left(px(left)).top(px(top)).w(px(width)).h(px(1.)).bg(color);
    line.opacity(0.).group_hover(group, |style| style.opacity(1.))
}

impl RenderOnce for LinkLabel {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let takes = self.focusable && !self.disabled;
        let focus = if self.action { crate::button::take_focus(&self.id, self.focus.clone(), takes, window, cx) } else { None };
        let focused = focus.as_ref().is_some_and(|focus| focus.is_focused(window)) && window.is_window_active();
        let label_size = match &self.icon_after {
            Some((_, gap, _)) if *gap == LABEL_ICON_GAP => Self::size_with_icon(&self.text, window, cx),
            icon => Self::size(&self.text, icon.is_some(), window, cx),
        };
        let theme = cx.theme();
        let color = self.color.unwrap_or_else(|| theme.color_or("Link.activeForeground", 0x548AF7));
        let disabled = self.disabled;
        let gray = theme.color_or("Label.disabledForeground", 0x999999);
        let color = if disabled { theme.color_opt("Link.disabledForeground").unwrap_or(gray) } else { color };
        let weight = if self.bold { gpui::FontWeight::BOLD } else { gpui::FontWeight::NORMAL };
        let font = gpui::Font { weight, ..crate::fonts::ui_font(&theme.ui_font_family) };
        let size = self.font_size.unwrap_or(theme.ui_font_size);
        let metrics = FontMetrics::new(&theme.ui_font_family, size, weight, cx);
        let text_width = f32::from(java_string_width(&self.text, &font, size, window));
        let (width, height) = if self.font_size.is_some() || self.bold { (text_width, metrics.height as f32) } else { label_size };
        let baseline = metrics.label_baseline(0, height as i32);
        let group = SharedString::from(format!("link-{:?}", self.id));
        let underline = if self.html {
            vec![html_underline(baseline as f32, text_width, color, window)(group.clone())]
        } else {
            let own = |(shift, usual, hovered)| {
                let line = |color| own_underline(group.clone(), baseline as f32 + shift, text_width, color);
                let usual = line(usual).opacity(1.).group_hover(group.clone(), |style| style.opacity(0.));
                vec![usual, line(hovered)]
            };
            // `ActionLink`'s underline is as wide as its text. A drawn line covers its last pixel too, which is outside of a
            // component without an icon there.
            let width = if self.font_size.is_some() || self.action { text_width } else { (text_width + 1.).min(width) };
            self.underline.map_or_else(|| vec![hover_line(group.clone(), (0., baseline as f32 + 1.), width, color)], own)
        };
        let (above, left, below, right) = self.reach;
        let label = div()
            .relative()
            .w(px(width))
            .h(px(height))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(metrics.top_for_baseline(baseline))
                    .line_height(metrics.line_height())
                    .whitespace_nowrap()
                    .font(font)
                    .text_size(size)
                    .text_color(color)
                    .child(self.text),
            )
            .children(underline.into_iter().filter(|_| !disabled))
            .children(self.icon_after.map(|(icon, gap, lower)| {
                let top = icon_top(ICON_SIZE as i32, metrics.height, height as i32);
                div().absolute().left(px(text_width + gap)).top(px(top as f32 + lower)).child(icon)
            }));
        let mut link = div()
            .id(self.id.clone())
            .group(group)
            .relative()
            .flex_none()
            .pt(px(above))
            .pl(px(left))
            .pb(px(below))
            .pr(px(right))
            .mt(px(-above))
            .ml(px(-left))
            .mb(px(-below))
            .mr(px(-right))
            .when(!disabled, |link| link.cursor_pointer())
            .child(label);
        link = link.on_any_mouse_down(|_, window, _| window.prevent_default());
        let mut handler = self.on_click.filter(|_| !disabled);
        if !self.action {
            let stayed;
            (link, stayed) = crate::press::ends_outside(link, &self.id, window, cx);
            handler = handler.map(|handler| -> ClickHandler {
                std::rc::Rc::new(move |event, window, cx| {
                    if stayed.get() {
                        handler(event, window, cx)
                    }
                })
            });
        }
        if let Some(focus) = focus {
            let opens = handler.clone().filter(|_| self.opens_popup);
            let down = window.use_keyed_state((self.id.clone(), "down"), cx, |_, _| std::rc::Rc::new(std::cell::Cell::new(false)));
            let down = down.read(cx).clone();
            let pressed = down.clone();
            link = link.track_focus(&focus).capture_key_down(move |event, window, cx| match event.keystroke.key.as_str() {
                _ if event.keystroke.modifiers.modified() => {}
                // The dialog's default button takes it.
                "enter" => window.prevent_default(),
                "down" if self.opens_popup => {
                    pressed.set(true);
                    cx.stop_propagation();
                }
                _ => {}
            });
            // Down is another Space (`DropDownLink`'s input map): the link clicks as it comes up.
            if let Some(open) = opens {
                link = link.on_key_up(move |event, window, cx| {
                    if event.keystroke.key == "down" && down.take() {
                        open(&ClickEvent::default(), window, cx);
                    }
                });
            }
            if focused {
                link =
                    link.child(focus_ring(cx.theme().color_chain(&["Link.focusedBorderColor", "Component.focusedBorderColor"], 0x466D94)));
            }
        }
        if let Some(handler) = handler {
            link = link.on_click(move |event, window, cx| handler(event, window, cx));
        }
        if self.opens_popup {
            link = crate::popup_window::opens_popup(link);
        }
        link
    }
}

/// A focused action link's outline, around it and its focus insets (`RectanglePainter.DRAW`).
fn focus_ring(color: Hsla) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let (x, y) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
            let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            let mut path = crate::java2d::round_rectangle(x, y, width, height, FOCUS_ARC, FOCUS_ARC);
            path.extend(crate::java2d::round_rectangle(x + 1., y + 1., width - 2., height - 2., FOCUS_ARC - 2., FOCUS_ARC - 2.));
            crate::java2d::fill_even_odd(&path, color, bounds, window, cx);
        },
    )
    .absolute()
    .top_0()
    .left(px(-ACTION_FOCUS_INSET))
    .right(px(-ACTION_FOCUS_INSET))
    .h_full()
}
