// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/codeInsight/hint/HintManagerImpl.java
// - platform/platform-impl/src/com/intellij/codeInsight/hint/HintUtil.java
// - platform/platform-impl/src/com/intellij/codeInsight/hint/LineTooltipRenderer.java (createLayoutingPanel)
// - platform/platform-impl/src/com/intellij/ide/IdeTooltipManager.kt
// - platform/platform-impl/src/com/intellij/ui/BalloonImpl.java
// - platform/platform-impl/src/com/intellij/ui/HintHint.java
// - platform/platform-impl/src/com/intellij/ui/LightweightHint.java

//! An editor's information hint (`HintManager.showInformationHint`): a balloon in the frame pointing at a place in the
//! text, shown at once and without a fade, until a key, a press outside it or the mouse moving away hides it.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Div, Hsla, InteractiveElement as _, IntoElement, MouseDownEvent, MouseMoveEvent, ParentElement, Pixels, SharedString,
    Styled, Window, canvas, div, px,
};

use crate::FontMetrics;
use crate::balloon::{self, BalloonStyle, Placement, Position};
use crate::ide_tooltip::{AUTO_DISMISS_DEAD_ZONE, TooltipLook, contains, is_movement_towards};
use crate::popup_window::{PopupCornerType, corner_radius};
use crate::theme::ActiveTheme;
use crate::wrapped_text::{Run, WrappedText, height, layout, layout_spaced, natural_width, soft_breaks};

/// `LimitedWidthJBHtmlPane.getPreferredSize`: the most of the frame's width the text takes.
const FIT_WIDTH: f32 = 0.8;
/// `AllIcons.General.BalloonError`'s size, and `HintLabel`'s gap after it.
const ICON_SIZE: f32 = 16.;
const ICON_GAP: f32 = 6.;

/// A paragraph after the text (`<p style="margin-top:5pt;">`): its margin and the padding and line height of
/// `JBHtmlPaneStyleSheetRulesProvider`'s paragraphs, 4 of whose pixels Swing takes for 5.
const PARAGRAPH_MARGIN: f32 = 5.;
const PARAGRAPH_PADDING: f32 = 5.;
const PARAGRAPH_LINE_HEIGHT: f32 = 1.25;

/// `HintHint.Status`.
#[derive(Clone, Copy, PartialEq)]
enum Status {
    Info,
    Warning,
    Error,
}

/// The balloon of an editor's hint: `insets` are the top, left, bottom and right ones.
pub(crate) fn style(fill: Hsla, border: Hsla, insets: (f32, f32, f32, f32), line_height: f32, cx: &App) -> BalloonStyle {
    BalloonStyle {
        fill,
        border,
        arc: corner_radius(PopupCornerType::RoundedMultilineTooltip, cx),
        insets,
        // `LightweightHint.showAwtTooltip`.
        pointer_width: 16.,
        pointer_length: 8.,
        pointer_to_start: true,
        // `HintManagerImpl.createHintHint`.
        callout_shift: (line_height * 0.1).trunc(),
        position_change_shift: line_height,
        pointer_fill: None,
        ..BalloonStyle::tooltip(cx.theme())
    }
}

/// `HintHint.Status.Info`: `JBUI.CurrentTheme.Editor.Tooltip`'s foreground, background and border.
fn info_colors(cx: &App) -> (Hsla, Hsla, Hsla) {
    let theme = cx.theme();
    let dark = theme.is_dark();
    (
        theme.color_chain(&["Editor.ToolTip.foreground", "ToolTip.foreground"], if dark { 0xBFBFBF } else { 0 }),
        theme.color_chain(&["Editor.ToolTip.background", "ToolTip.background"], if dark { 0x3C3F41 } else { 0xF2F2F2 }),
        theme.color_or("Editor.ToolTip.border", if dark { 0x43454A } else { 0xC9CCD6 }),
    )
}

/// `EditorGutterComponentImpl.showToolTip`'s border insets, and those of the panel inside
/// (`LineTooltipRenderer.createLayoutingPanel`): the top, left, bottom and right ones.
const GUTTER_INSETS: (f32, f32, f32, f32) = (0., 2., 4., 0.);
const GUTTER_PADDING: (f32, f32, f32, f32) = (10., 20., 10., 12.);

fn gutter_tooltip(position: Position, cx: &App) -> TooltipLook {
    let (_, fill, border) = info_colors(cx);
    // `HintHint` without a callout shift and a shift for another side.
    TooltipLook { style: style(fill, border, GUTTER_INSETS, 0., cx), position }
}

/// The balloon with a gutter icon's tooltip (`EditorGutterComponentImpl.computeTooltipInBackground`), at the icon's right.
pub fn gutter_tooltip_at_right(cx: &App) -> TooltipLook {
    gutter_tooltip(Position::AtRight, cx)
}

/// The same below it.
pub fn gutter_tooltip_below(cx: &App) -> TooltipLook {
    gutter_tooltip(Position::Below, cx)
}

/// The text of a gutter icon's tooltip, as wide as it is or fits the frame, with the most it may take.
fn gutter_tooltip_text(text: &SharedString, window: &Window, cx: &App) -> (Vec<Run>, f32, f32) {
    let theme = cx.theme();
    let font = crate::fonts::ui_font(&theme.ui_font_family);
    let fit_width = (f32::from(window.viewport_size().width) * FIT_WIDTH).trunc();
    let text = soft_breaks(&text.split_whitespace().collect::<Vec<_>>().join(" "));
    let runs = vec![Run::new(text, font, info_colors(cx).0)];
    let width = natural_width(&runs, theme.ui_font_size, window, cx).min(fit_width);
    (runs, width, fit_width)
}

/// The size of a gutter icon's tooltip inside its balloon.
pub fn gutter_tooltip_size(text: &SharedString, window: &Window, cx: &App) -> (f32, f32) {
    let (runs, width, fit_width) = gutter_tooltip_text(text, window, cx);
    let (top, left, bottom, right) = GUTTER_PADDING;
    let text_height = height(&layout(&runs, fit_width, cx.theme().ui_font_size, false, window, cx));
    (left + width + right, top + text_height + bottom)
}

/// What a gutter icon's tooltip shows in its balloon.
pub fn gutter_tooltip_content(text: &SharedString, window: &Window, cx: &App) -> AnyElement {
    let (runs, _, fit_width) = gutter_tooltip_text(text, window, cx);
    let (top, left, ..) = GUTTER_PADDING;
    // Laid out in the most it may take: at its own width, rounding could wrap a text that fits.
    div().pt(px(top)).pl(px(left)).child(WrappedText::new(runs, fit_width, cx.theme().ui_font_size)).into_any_element()
}

/// `HintManagerImpl.getHintPosition`: over or under the line at `line`, on its other side when the content doesn't fit there.
pub(crate) fn place(
    style: &BalloonStyle,
    content: (f32, f32),
    line: (f32, f32),
    line_height: f32,
    position: Position,
    pane: (f32, f32),
) -> Placement {
    let (above, under) = (line.1, line.1 + line_height);
    let (y, position) = match position {
        Position::Above if above < 0. && under + content.1 <= pane.1 => (under, position),
        Position::Above => (above, position),
        Position::Below if under + content.1 > pane.1 && above >= 0. => (above, position),
        Position::Below | Position::AtLeft | Position::AtRight => (under, position),
    };
    balloon::place(style, content, (line.0, y), position, pane)
}

/// A link on a line of its own under a hint's text.
#[derive(Clone)]
pub struct HintLink {
    pub text: SharedString,
    /// Plain text after it, as its shortcut.
    pub suffix: SharedString,
    pub run: Rc<dyn Fn(&mut Window, &mut App)>,
    /// Whether both are in `JBColor.GRAY`.
    pub is_gray: bool,
}

/// The lines of a hint, one part under the other, and how large they are.
struct Lines {
    width: f32,
    height: f32,
    fit_width: f32,
    size: Pixels,
    element: Div,
}

impl Lines {
    /// Adds `runs`, whose lines are `line_height` times as tall as the font.
    fn add(&mut self, runs: Vec<Run>, line_height: Option<f32>, window: &Window, cx: &App) {
        let lines = layout_spaced(&runs, self.fit_width, self.size, false, line_height, window, cx);
        // Laid out in the most it may take: at its own width, rounding could wrap a text that fits.
        let text = WrappedText::new(runs.clone(), self.fit_width, self.size).line_height(line_height);
        self.put(&runs, height(&lines), text, window, cx);
    }

    /// Adds a line whose first run is a link.
    fn add_link(&mut self, runs: Vec<Run>, open: Rc<dyn Fn(&SharedString, &mut Window, &mut App)>, window: &Window, cx: &App) {
        let tall = height(&layout(&runs, self.fit_width, self.size, false, window, cx));
        let text = WrappedText::new(runs.clone(), self.fit_width, self.size).links(vec![Some(SharedString::default()), None], open);
        self.put(&runs, tall, text, window, cx);
    }

    fn put(&mut self, runs: &[Run], tall: f32, text: WrappedText, window: &Window, cx: &App) {
        self.width = self.width.max(natural_width(runs, self.size, window, cx).min(self.fit_width));
        let element = std::mem::replace(&mut self.element, div());
        self.element = element.child(div().absolute().left_0().top(px(self.height)).child(text));
        self.height += tall;
    }
}

/// A hint's text and where it goes, with what the mouse did since it showed.
#[derive(Clone)]
pub struct EditorHint {
    pub text: SharedString,
    pub position: Position,
    paragraph: Option<SharedString>,
    link: Option<HintLink>,
    status: Status,
    previous: Rc<Cell<Option<(f32, f32)>>>,
    hide_request: Rc<Cell<u64>>,
}

impl EditorHint {
    pub fn new(text: impl Into<SharedString>, position: Position) -> Self {
        Self {
            text: text.into(),
            position,
            paragraph: None,
            link: None,
            status: Status::Info,
            previous: Default::default(),
            hide_request: Default::default(),
        }
    }

    /// A paragraph after the text.
    pub fn paragraph(self, text: Option<impl Into<SharedString>>) -> Self {
        Self { paragraph: text.map(Into::into), ..self }
    }

    /// A link on the last line, which hides the hint.
    pub fn link(self, link: HintLink) -> Self {
        Self { link: Some(link), ..self }
    }

    /// `HintHint.Status.Error`.
    pub fn error(self) -> Self {
        Self { status: Status::Error, ..self }
    }

    /// `HintHint.Status.Warning`.
    pub fn warning(self) -> Self {
        Self { status: Status::Warning, ..self }
    }

    /// The balloon in the frame. `line` is the top of the line it is for, at the hint's place in the window; `on_hide`
    /// runs when the mouse hides it.
    pub fn render(
        &self,
        line: (f32, f32),
        line_height: f32,
        on_hide: impl Fn(&mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let theme = cx.theme();
        let (foreground, info_fill, info_border) = info_colors(cx);
        let fill = match self.status {
            Status::Error => theme.color_or("Editor.ToolTip.errorBackground", 0),
            Status::Warning => theme.color_or("Editor.ToolTip.warningBackground", 0),
            Status::Info => info_fill,
        };
        let border = match self.status {
            Status::Error => theme.color_or("Editor.ToolTip.errorBorder", 0),
            Status::Warning => theme.color_or("Editor.ToolTip.warningBorder", 0),
            Status::Info => info_border,
        };
        // `HintHint.applyStatus`.
        let style = style(fill, border, (12., 12., 14., 12.), line_height, cx);
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let size = theme.ui_font_size;
        let viewport = window.viewport_size();
        let pane = (f32::from(viewport.width), f32::from(viewport.height));
        let fit_width = (pane.0 * FIT_WIDTH).trunc();
        let on_hide: Rc<dyn Fn(&mut Window, &mut App)> = Rc::new(on_hide);
        let mut text = Lines { width: 0., height: 0., fit_width, size, element: div().relative() };
        text.add(vec![Run::new(soft_breaks(&self.text), font.clone(), foreground)], None, window, cx);
        if let Some(paragraph) = &self.paragraph {
            text.height += PARAGRAPH_MARGIN + PARAGRAPH_PADDING;
            text.add(vec![Run::new(soft_breaks(paragraph), font.clone(), foreground)], Some(PARAGRAPH_LINE_HEIGHT), window, cx);
            text.height += PARAGRAPH_PADDING;
            if self.link.is_some() {
                // The `<br>` after the paragraph is a line of its own.
                text.height += FontMetrics::new(&cx.theme().ui_font_family, size, gpui::FontWeight::NORMAL, cx).height as f32;
            }
        }
        if let Some(link) = &self.link {
            let (color, after) = match link.is_gray {
                true => (crate::color_util::gray(), crate::color_util::gray()),
                false => (cx.theme().color_or("Link.activeForeground", 0x548AF7), foreground),
            };
            let runs = vec![Run::new(link.text.clone(), font.clone(), color), Run::new(link.suffix.clone(), font, after)];
            let (run, hide) = (link.run.clone(), on_hide.clone());
            let open = move |window: &mut Window, cx: &mut App| {
                hide(window, cx);
                run(window, cx);
            };
            text.add_link(runs, Rc::new(move |_, window, cx| open(window, cx)), window, cx);
        }
        let Lines { width, height: text_height, element: text, .. } = text;
        // `HintLabel`: the status's icon at the top left, a gap from the text.
        let status_icon = match self.status {
            Status::Info => None,
            Status::Warning => Some("expui/status/warning.svg"),
            Status::Error => Some("expui/status/error.svg"),
        };
        let icon = if status_icon.is_some() { ICON_SIZE + ICON_GAP } else { 0. };
        let content = (icon + width, if status_icon.is_some() { text_height.max(ICON_SIZE) } else { text_height });
        let placement = place(&style, content, line, line_height, self.position, pane);
        let watch = self.watch_mouse(placement, style, on_hide);
        // The text's pane takes the mouse; the balloon around it doesn't (`setBlockClicksThroughBalloon` is off).
        let text = div()
            .relative()
            .child(div().pl(px(icon)).child(text.w(px(width)).h(px(text_height)).occlude()))
            .children(status_icon.map(|path| div().absolute().left_0().top_0().child(crate::icon(path))))
            .child(watch)
            .into_any_element();
        balloon::render(&style, &placement, 1., text, window, cx)
    }

    /// `BalloonImpl`'s activity listener and `IdeTooltipManager.eventDispatched`, whose tooltip belongs to the whole
    /// frame: a press outside the balloon hides it, and a move that is neither over it nor toward it does so soon after.
    fn watch_mouse(
        &self,
        placement: Placement,
        style: BalloonStyle,
        on_hide: Rc<dyn Fn(&mut Window, &mut App)>,
    ) -> impl IntoElement + use<> {
        let bounds = placement.component_bounds(&style);
        let (previous, hide_request) = (self.previous.clone(), self.hide_request.clone());
        let at = |position: gpui::Point<Pixels>| (f32::from(position.x), f32::from(position.y));
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let hide = on_hide.clone();
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                    if phase.capture() && !contains(bounds, at(event.position)) {
                        hide(window, cx);
                    }
                });
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if !phase.capture() {
                        return;
                    }
                    let mouse = at(event.position);
                    let stays = contains(bounds, mouse) || is_movement_towards(previous.get(), mouse, bounds);
                    previous.set(Some(mouse));
                    let request = hide_request.get() + 1;
                    hide_request.set(request);
                    if stays {
                        return;
                    }
                    let (hide, hide_request) = (on_hide.clone(), hide_request.clone());
                    window
                        .spawn(cx, async move |cx| {
                            cx.background_executor().timer(AUTO_DISMISS_DEAD_ZONE).await;
                            cx.update(|window, cx| {
                                if hide_request.get() == request {
                                    hide(window, cx);
                                }
                            })
                            .ok();
                        })
                        .detach();
                });
            },
        )
        .absolute()
        .size(px(0.))
    }
}
