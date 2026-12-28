// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/ToolWindowManagerNotifications.kt
// - platform/platform-impl/src/com/intellij/ui/BalloonImpl.java
// - platform/platform-impl/src/com/intellij/openapi/ui/impl/ShadowBorderPainter.java
// - platform/platform-impl/src/com/intellij/ui/popup/PopupFactoryImpl.java (createHtmlTextBalloonBuilder)
// - platform/platform-impl/src/com/intellij/notification/impl/NotificationsManagerImpl.java (tool window notifications)

//! A tool window's notification (`ToolWindowManager.notifyByBalloon`, as the New UI shows it for
//! a square stripe button): a balloon beside the button, its pointer at the button's edge,
//! holding the message and the actions' links. It fades in and stays until a click outside it, a
//! key, an action or a link hides it (`BalloonImpl`).

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    App, Context, Hsla, InteractiveElement as _, IntoElement, ParentElement, Pixels, Point, Render, SharedString, Styled, Window, div,
    point, px,
};

use crate::balloon::{self, BalloonStyle, Pane, Placement, PointerPlace, Position};
use crate::wrapped_text::{self, Run, WrappedText};
use crate::{ActiveTheme, FontMetrics, Theme};

/// The balloon's kind (`MessageType`), which picks its colors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageType {
    Info,
    Warning,
    Error,
}

/// Where a balloon shows.
#[derive(Clone, Copy, Debug)]
pub struct BalloonPlace {
    /// The point it points at, in the window.
    pub point: Point<Pixels>,
    /// The side it is on if it fits there; without one it has no pointer and lies over the point (`setShowPointer(false)`).
    pub position: Option<Position>,
}

/// Where a balloon shows, asked for each time it is drawn, as what it points at may move or be laid
/// out first (`PositionTracker`). It doesn't show without one.
pub type BalloonTarget = Rc<dyn Fn(&Window, &App) -> Option<BalloonPlace>>;

/// A link under the balloon's text, and what it runs.
#[derive(Clone)]
pub struct BalloonLink {
    prefix: SharedString,
    text: SharedString,
    suffix: SharedString,
    is_action: bool,
    run: Rc<dyn Fn(&mut Window, &mut App)>,
}

impl BalloonLink {
    /// A link on a line of its own.
    pub fn new(text: impl Into<SharedString>, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self { prefix: "".into(), text: text.into(), suffix: "".into(), is_action: false, run: Rc::new(run) }
    }

    /// A notification's action: they are beside each other.
    pub fn action(text: impl Into<SharedString>, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self { is_action: true, ..Self::new(text, run) }
    }

    /// Plain text before the link.
    pub fn prefix(self, prefix: impl Into<SharedString>) -> Self {
        Self { prefix: prefix.into(), ..self }
    }

    /// Plain text after the link, as its shortcut.
    pub fn suffix(self, suffix: impl Into<SharedString>) -> Self {
        Self { suffix: suffix.into(), ..self }
    }
}

/// The New UI's border insets (`setBorderInsets(9, 7, 11, 7)`): top, left, bottom, right. The content's padding
/// (`Borders.empty(2, 4)`), the pointer (`setPointerSize(16, 8)`: its base along the edge and its length) and the corners' radius
/// (`setCornerRadius(8)`).
const BORDER_INSETS: (f32, f32, f32, f32) = (9., 7., 11., 7.);
const PADDING_Y: f32 = 2.;
const PADDING_X: f32 = 4.;
const POINTER: (f32, f32) = (16., 8.);
const ARC: f32 = 8.;
/// The icon's size, and `(int)(JLabel.getIconTextGap() * 1.5)`.
const ICON_SIZE: f32 = 16.;
const ICON_GAP: f32 = 6.;
/// `IdeTooltipManager`: text wider than this share of the window wraps.
const MAX_WIDTH_SHARE: f32 = 0.8;
/// The fade-in and fade-out (`BalloonPopupBuilderImpl`'s animation cycle).
const FADE_CYCLE: Duration = Duration::from_millis(500);
/// `BalloonImpl`: clicks in the first 100 ms after showing don't hide it.
const CLICK_GUARD: Duration = Duration::from_millis(100);

struct Shown {
    text: SharedString,
    icon: Option<SharedString>,
    kind: MessageType,
    links: Vec<BalloonLink>,
    /// The point the pointer's tip touches, in the window.
    target: BalloonTarget,
    opacity: f32,
    since: Instant,
    hiding: bool,
    generation: u64,
    /// The balloon's shape in the window, for clicks.
    shape: Rc<RefCell<Option<gpui::Bounds<Pixels>>>>,
}

/// The balloon a window shows for its tool windows (one at a time, as each tool window entry
/// keeps one).
#[derive(Default)]
pub struct ToolWindowBalloon {
    shown: Option<Shown>,
    generation: u64,
}

impl ToolWindowBalloon {
    /// Shows `text` (a newline breaks the line) at `target`, replacing the one showing, with an icon before the text
    /// (`ToolWindowBalloonShowOptions.icon`).
    pub fn show(
        &mut self,
        icon: Option<SharedString>,
        text: SharedString,
        kind: MessageType,
        links: Vec<BalloonLink>,
        target: BalloonTarget,
        cx: &mut Context<Self>,
    ) {
        self.generation += 1;
        let generation = self.generation;
        self.shown = Some(Shown {
            text,
            icon,
            kind,
            links,
            target,
            opacity: 0.,
            since: Instant::now(),
            hiding: false,
            generation,
            shape: Rc::default(),
        });
        balloon::fade(FADE_CYCLE, cx, move |this, progress, cx| {
            let Some(shown) = this.shown.as_mut().filter(|shown| shown.generation == generation && !shown.hiding) else {
                return false;
            };
            shown.opacity = progress;
            cx.notify();
            true
        })
        .detach();
        cx.notify();
    }

    pub fn is_visible(&self) -> bool {
        self.shown.as_ref().is_some_and(|shown| !shown.hiding)
    }

    /// Fades the balloon out (`BalloonImpl.hide`).
    pub fn hide(&mut self, cx: &mut Context<Self>) {
        let Some(shown) = self.shown.as_mut().filter(|shown| !shown.hiding) else { return };
        shown.hiding = true;
        let generation = shown.generation;
        let from = shown.opacity;
        balloon::fade(FADE_CYCLE, cx, move |this, progress, cx| {
            let Some(shown) = this.shown.as_mut().filter(|shown| shown.generation == generation) else { return false };
            shown.opacity = from.min(1. - progress);
            if progress >= 1. {
                this.shown = None;
            }
            cx.notify();
            true
        })
        .detach();
    }

    /// A mouse press in the window (`BalloonImpl`'s AWT listener): outside the balloon, after its
    /// first moments, it hides; inside, a middle click or a Shift-click hides it.
    pub fn mouse_down(&mut self, event: &gpui::MouseDownEvent, cx: &mut Context<Self>) {
        let Some(shown) = self.shown.as_ref().filter(|shown| !shown.hiding) else { return };
        let inside = shown.shape.borrow().is_some_and(|bounds| bounds.contains(&event.position));
        if inside && crate::press::is_close_press(event) || !inside && shown.since.elapsed() >= CLICK_GUARD {
            self.hide(cx);
        }
    }
}

/// `MessageType`'s colors: the fill, the border and the text. The New UI shows information in
/// the editor tooltip's colors (`HintHint.Status.Info`).
pub(crate) fn colors(kind: MessageType, theme: &Theme) -> (Hsla, Hsla, Hsla) {
    let text = |key: &str| theme.color_chain(&[key, "ToolTip.foreground"], 0xD1D3D9);
    match kind {
        MessageType::Info => (
            theme.color_or("Editor.ToolTip.background", 0x26282C),
            theme.color_or("Editor.ToolTip.border", 0x33353B),
            text("Editor.ToolTip.foreground"),
        ),
        MessageType::Warning => (
            theme.color_or("Notification.ToolWindow.warningBackground", 0x44321D),
            theme.color_or("Notification.ToolWindow.warningBorderColor", 0x694820),
            text("Notification.ToolWindow.warningForeground"),
        ),
        MessageType::Error => (
            theme.color_or("Notification.ToolWindow.errorBackground", 0x56272B),
            theme.color_or("Notification.ToolWindow.errorBorderColor", 0x80383E),
            text("Notification.ToolWindow.errorForeground"),
        ),
    }
}

/// Its look (`ToolWindowManagerNotifications`), with the pointer near its top or left end (`setPointerShiftedToStart`).
fn style(fill: Hsla, border: Hsla) -> BalloonStyle {
    BalloonStyle {
        fill,
        border,
        arc: ARC,
        insets: BORDER_INSETS,
        pointer: Some(POINTER),
        shadow: balloon::SHADOW_SIZE,
        container_insets: balloon::CONTAINER_INSETS,
        callout_shift: 0.,
        pointer_place: PointerPlace::Start,
        position_change_shift: 0.,
        pointer_fill: None,
        blocks_clicks: false,
    }
}

/// `BalloonImpl.show`: where the balloon for `target` goes in a window's pane.
fn place(style: &BalloonStyle, content: (f32, f32), target: BalloonPlace, pane: Pane) -> Placement {
    let point = (f32::from(target.point.x), f32::from(target.point.y));
    match target.position {
        Some(position) => balloon::place(style, content, point, position, pane),
        None => {
            let placement = balloon::place_without_pointer(style, content, (point.0, point.1 - pane.top), (pane.width, pane.height));
            Placement { y: placement.y + pane.top, target: point, ..placement }
        }
    }
}

impl Render for ToolWindowBalloon {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some((shown, target)) = self.shown.as_ref().and_then(|shown| Some((shown, (shown.target)(window, cx)?))) else {
            return div().into_any_element();
        };
        let theme = cx.theme();
        let (fill, border, foreground) = colors(shown.kind, theme);
        let link_color = theme.color_or("Link.activeForeground", 0x71A1FE);
        let size = theme.ui_font_size;
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let metrics = FontMetrics::new(&theme.ui_font_family, size, gpui::FontWeight::NORMAL, cx);
        let viewport = window.viewport_size();
        let max_width = (f32::from(viewport.width) * MAX_WIDTH_SHARE).floor();

        // The message, wrapped; a line with inline code laid out as one row of text and chips; the links under it.
        let mut rows: Vec<Row> = Vec::new();
        let mut y = 0.;
        let code_style = CodeStyle::new(fill, window, cx);
        for line in shown.text.split('\n').filter(|_| !shown.text.is_empty()) {
            if line.contains("<code>") {
                let row = code_row(line, y, &font, size, foreground, &metrics, &code_style, window, cx);
                y += row.height();
                rows.push(row);
            } else {
                let run =
                    Run { wide: wrapped_text::is_wide(&shown.text), ..Run::new(wrapped_text::soft_breaks(line), font.clone(), foreground) };
                let lines = wrapped_text::layout(&[run], max_width, size, true, window, cx);
                let height = wrapped_text::height(&lines);
                rows.push(Row::Text { top: y, lines, height });
                y += height;
            }
        }
        let (mut link_runs, mut links) = (Vec::new(), Vec::new());
        for (index, link) in shown.links.iter().enumerate() {
            let start = match index {
                0 => "",
                _ if link.is_action => " ",
                _ => "\n",
            };
            let mut add = |text: &str, color| link_runs.push(Run::new(wrapped_text::soft_breaks(text), font.clone(), color));
            add(&format!("{start}{}", link.prefix), foreground);
            add(&link.text, link_color);
            add(&link.suffix, foreground);
            links.extend([None, Some(SharedString::from(index.to_string())), None]);
        }
        let link_lines = wrapped_text::layout(&link_runs, max_width, size, true, window, cx);
        let links_y = y;
        let text_height = if shown.links.is_empty() { y } else { y + wrapped_text::height(&link_lines) };
        let text_width =
            rows.iter().map(Row::width).chain(link_lines.iter().map(wrapped_text::Line::natural_width)).fold(0., f32::max).ceil();
        // `createHtmlTextBalloonBuilder`: the icon at the top left, the text after one and a half of
        // a label's icon gaps.
        let icon_room = if shown.icon.is_some() { ICON_SIZE + ICON_GAP } else { 0. };
        let text_height = if shown.icon.is_some() { text_height.max(ICON_SIZE) } else { text_height };

        let content_size = (icon_room + text_width + 2. * PADDING_X, text_height + 2. * PADDING_Y);
        let style = style(fill, border);
        let placement = place(&style, content_size, target, Pane::of(window, cx));
        *shown.shape.borrow_mut() =
            Some(gpui::Bounds::new(point(px(placement.x), px(placement.y)), gpui::size(px(placement.width), px(placement.height))));

        // The text's pane takes the mouse; the balloon around it doesn't (`setBlockClicksThroughBalloon` is off).
        let mut content =
            div().absolute().left(px(PADDING_X + icon_room)).top(px(PADDING_Y)).w(px(text_width)).h(px(text_height)).occlude();
        for row in &rows {
            content = row.render(content, &metrics, size, &code_style, cx);
        }

        let icon = shown.icon.clone().map(|icon| div().absolute().left(px(PADDING_X)).top(px(PADDING_Y)).child(crate::icon(icon)));
        if !shown.links.is_empty() {
            let (this, shown_links) = (cx.weak_entity(), shown.links.clone());
            let open = move |index: &SharedString, window: &mut Window, cx: &mut App| {
                let Some(link) = index.parse().ok().and_then(|index: usize| shown_links.get(index)) else { return };
                // `BalloonHyperlinkListener`: the balloon hides, then the link runs.
                this.update(cx, |this, cx| this.hide(cx)).ok();
                (link.run)(window, cx);
            };
            let text = WrappedText::new(link_runs, max_width, size).laid_out(link_lines).links(links, Rc::new(open));
            content = content.child(div().absolute().left_0().top(px(links_y)).child(text));
        }

        let content = div().relative().w(px(content_size.0)).h(px(content_size.1)).children(icon).child(content);
        balloon::render(&style, &placement, shown.opacity, content.into_any_element(), window, cx)
    }
}

/// `JBHtmlPane`'s inline code (`code { padding: 1px 4px; margin: 1px 0px }` in Swing's CSS
/// pixels, which are 1.3 of a pixel without W3C length units, truncated by `InlineViewEx`): its
/// font, colors and insets.
struct CodeStyle {
    font: gpui::Font,
    size: Pixels,
    metrics: FontMetrics,
    background: Hsla,
    foreground: Hsla,
}

/// `InlineViewEx`'s insets: the padding (1 above and below, 5 at the sides) and the margin (1
/// above and below).
const CODE_PADDING_Y: f32 = 1.;
const CODE_PADDING_X: f32 = 5.;
const CODE_MARGIN_Y: f32 = 1.;
/// `DocumentationSettings.getMonospaceFontSizeCorrection(true)`: 96% of the text's size (90 on
/// Windows 10 and later).
const CODE_FONT_PERCENT: f32 = if cfg!(target_os = "windows") { 90. } else { 96. };

impl CodeStyle {
    fn new(pane_background: Hsla, _window: &Window, cx: &App) -> Self {
        let theme = cx.theme();
        // `EditorCssFontResolver`: the editor scheme's font at the code's size, no ligatures.
        let size = px((f32::from(theme.ui_font_size) * CODE_FONT_PERCENT / 100.).floor());
        let font = crate::fonts::ui_font(&theme.editor_font_family);
        let metrics = FontMetrics::new(&theme.editor_font_family, size, gpui::FontWeight::NORMAL, cx);
        // `ControlColorStyleBuilder`: `Code.Inline.backgroundColor` over the pane's background at
        // `Code.Inline.backgroundOpacity` percent (`mixColors`, truncating each channel).
        let color = theme.color_opt("Code.Inline.backgroundColor").unwrap_or_else(|| gpui::rgb(0x73767C).into());
        let opacity = theme.int("Code.Inline.backgroundOpacity", 26) as u32;
        let (base, over) = (pane_background.to_rgb(), color.to_rgb());
        let channel = |b: f32, c: f32| {
            let (b, c) = ((b * 255.).round() as u32, (c * 255.).round() as u32);
            (((100 - opacity) * b + opacity * c) / 100) as f32 / 255.
        };
        let background = gpui::Rgba { r: channel(base.r, over.r), g: channel(base.g, over.g), b: channel(base.b, over.b), a: 1. }.into();
        // `fallbackToEditorForeground`: the scheme's text color.
        let foreground = crate::current_theme::editor::foreground(theme);
        Self { font, size, metrics, background, foreground }
    }

    /// The radius of `Code.Inline.borderRadius`, an arc's diameter.
    fn radius(cx: &App) -> f32 {
        cx.theme().int("Code.Inline.borderRadius", 10) as f32 / 2.
    }
}

/// A piece of a row: text, or inline code with its chip's width.
enum Piece {
    Text { x: f32, text: String },
    Code { x: f32, width: f32, text: String },
}

/// A row of the message: wrapped plain text, or one line of text and inline code aligned on a
/// baseline (`ParagraphView.Row`'s baseline layout).
enum Row {
    Text { top: f32, lines: Vec<wrapped_text::Line>, height: f32 },
    Mixed { top: f32, height: f32, baseline: f32, pieces: Vec<Piece>, width: f32, color: Hsla },
}

impl Row {
    fn height(&self) -> f32 {
        match self {
            Row::Text { height, .. } | Row::Mixed { height, .. } => *height,
        }
    }

    fn width(&self) -> f32 {
        match self {
            Row::Text { lines, .. } => lines.iter().map(wrapped_text::Line::natural_width).fold(0., f32::max),
            Row::Mixed { width, .. } => *width,
        }
    }

    fn render(&self, mut content: gpui::Div, metrics: &FontMetrics, size: Pixels, code: &CodeStyle, cx: &App) -> gpui::Div {
        match self {
            Row::Text { top, lines, .. } => {
                for line in lines {
                    for piece in &line.pieces {
                        let baseline = (top + line.top + line.ascent) as i32;
                        content = content.child(
                            div()
                                .absolute()
                                .left(px(piece.x))
                                .top(metrics.top_for_baseline(baseline))
                                .line_height(metrics.line_height())
                                .whitespace_nowrap()
                                .font(piece.font.clone())
                                .text_size(size)
                                .text_color(piece.color)
                                .child(piece.text.clone()),
                        );
                    }
                }
            }
            Row::Mixed { top, baseline, pieces, color, .. } => {
                let baseline = top + baseline;
                for piece in pieces {
                    content = match piece {
                        Piece::Text { x, text } => content.child(
                            div()
                                .absolute()
                                .left(px(*x))
                                .top(metrics.top_for_baseline(baseline as i32))
                                .line_height(metrics.line_height())
                                .whitespace_nowrap()
                                .text_size(size)
                                .text_color(*color)
                                .child(text.clone()),
                        ),
                        // `paintControlBackgroundAndBorder`: the padding's box rounded, under the
                        // text inset by the padding.
                        Piece::Code { x, width, text } => {
                            let ascent = code.metrics.ascent as f32;
                            let descent = code.metrics.descent as f32;
                            content
                                .child(
                                    div()
                                        .absolute()
                                        .left(px(*x))
                                        .top(px(baseline - ascent - CODE_PADDING_Y))
                                        .w(px(*width))
                                        .h(px(ascent + descent + 2. * CODE_PADDING_Y))
                                        .rounded(px(CodeStyle::radius(cx)))
                                        .bg(code.background),
                                )
                                .child(
                                    div()
                                        .absolute()
                                        .left(px(x + CODE_PADDING_X))
                                        .top(code.metrics.top_for_baseline(baseline as i32))
                                        .line_height(code.metrics.line_height())
                                        .whitespace_nowrap()
                                        .font(code.font.clone())
                                        .text_size(code.size)
                                        .text_color(code.foreground)
                                        .child(text.clone()),
                                )
                        }
                    };
                }
            }
        }
        content
    }
}

/// A line with inline code as one row: the text's runs and the chips one after another, each
/// chip its code's advance and its padding wide (truncated, as `BoxView` lays children out), the
/// row as tall as the most any piece reaches above the baseline and below it.
#[allow(clippy::too_many_arguments)]
fn code_row(
    line: &str,
    top: f32,
    font: &gpui::Font,
    size: Pixels,
    foreground: Hsla,
    metrics: &FontMetrics,
    code: &CodeStyle,
    window: &Window,
    cx: &App,
) -> Row {
    let _ = cx;
    let measure = |text: &str, font: &gpui::Font, size: Pixels| f32::from(crate::text_metrics::java_string_width(text, font, size, window));
    let mut pieces = Vec::new();
    let mut x = 0.;
    let mut rest = line;
    let mut has_code = false;
    while !rest.is_empty() {
        match rest.find("<code>") {
            Some(start) => {
                let text = &rest[..start];
                if !text.is_empty() {
                    pieces.push(Piece::Text { x, text: text.to_owned() });
                    x += measure(text, font, size);
                }
                let after = &rest[start + "<code>".len()..];
                let end = after.find("</code>").unwrap_or(after.len());
                let text = &after[..end];
                let width = (measure(text, &code.font, code.size) + 2. * CODE_PADDING_X).floor();
                pieces.push(Piece::Code { x, width, text: text.to_owned() });
                x += width;
                has_code = true;
                rest = after.get(end + "</code>".len()..).unwrap_or("");
            }
            None => {
                pieces.push(Piece::Text { x, text: rest.to_owned() });
                x += measure(rest, font, size);
                rest = "";
            }
        }
    }
    let code_inset = CODE_PADDING_Y + CODE_MARGIN_Y;
    let (mut above, mut below) = (metrics.ascent as f32, metrics.descent as f32);
    if has_code {
        above = above.max(code.metrics.ascent as f32 + code_inset);
        below = below.max(code.metrics.descent as f32 + code_inset);
    }
    Row::Mixed { top, height: above + below, baseline: above, pieces, width: x, color: foreground }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f32, y: f32, position: Option<Position>) -> Placement {
        let style = style(gpui::black(), gpui::black());
        let (top, left, bottom, right) = BORDER_INSETS;
        let target = BalloonPlace { point: point(px(x), px(y)), position };
        place(&style, (200. - left - right, 60. - top - bottom), target, (1200., 800.).into())
    }

    /// Its side, origin and width.
    fn on(place: Placement) -> (Option<Position>, f32, f32, f32) {
        (place.pointer.then_some(place.position), place.x, place.y, place.width)
    }

    #[test]
    fn a_balloon_goes_to_the_side_with_room() {
        // A button on the left bar asks for the left, one on the right bar for the right.
        assert_eq!(on(at(35., 400., Some(Position::AtLeft))), (Some(Position::AtRight), 35., 380., 208.));
        assert_eq!(on(at(1166., 400., Some(Position::AtRight))), (Some(Position::AtLeft), 958., 380., 208.));
    }

    #[test]
    fn a_balloon_that_cannot_point_lies_over_the_point() {
        // At the frame's very edge (the More button of the right bar) and near the bottom.
        assert_eq!(on(at(1200., 400., Some(Position::AtLeft))), (None, 974., 370., 200.));
        assert!(!at(35., 790., Some(Position::AtLeft)).pointer);
        assert_eq!(on(at(600., 770., None)), (None, 500., 714., 200.));
    }
}
