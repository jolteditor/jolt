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
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    App, Context, Hsla, InteractiveElement as _, IntoElement, ParentElement, Pixels, Point, Render, RenderImage, SharedString, Styled,
    Window, canvas, div, point, px,
};

use crate::java2d::{self, Paint, Segment, Stroke, quad};
use crate::link_label::LinkLabel;
use crate::wrapped_text::{self, Run};
use crate::{ActiveTheme, FontMetrics, Theme};

/// The balloon's kind (`MessageType`), which picks its colors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageType {
    Info,
    Warning,
    Error,
}

/// The side of what it points at that a balloon is on (`Balloon.Position`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BalloonPosition {
    AtLeft,
    AtRight,
}

/// Where a balloon shows.
#[derive(Clone, Copy, Debug)]
pub struct BalloonPlace {
    /// The point it points at, in the window.
    pub point: Point<Pixels>,
    /// The side it is on if it fits there; without one it has no pointer and lies over the point (`setShowPointer(false)`).
    pub position: Option<BalloonPosition>,
}

/// Where a balloon shows, asked for each time it is drawn, as what it points at may move or be laid
/// out first (`PositionTracker`). It doesn't show without one.
pub type BalloonTarget = Rc<dyn Fn(&Window, &App) -> Option<BalloonPlace>>;

/// A line with a link, under the balloon's text, and what it runs.
#[derive(Clone)]
pub struct BalloonLink {
    /// Plain text before it.
    pub prefix: SharedString,
    pub text: SharedString,
    /// Plain text after it, as its shortcut.
    pub suffix: SharedString,
    pub run: Rc<dyn Fn(&mut Window, &mut App)>,
}

/// The New UI's border insets (`setBorderInsets(9, 7, 11, 7)`), the content's padding
/// (`Borders.empty(2, 4)`), the pointer (`setPointerSize(16, 8)`: its base along the edge and
/// its length) and the corners' radius (`setCornerRadius(8)`).
const BORDER_TOP: f32 = 9.;
const BORDER_LEFT: f32 = 7.;
const BORDER_BOTTOM: f32 = 11.;
const BORDER_RIGHT: f32 = 7.;
const PADDING_Y: f32 = 2.;
const PADDING_X: f32 = 4.;
const POINTER_WIDTH: f32 = 16.;
const POINTER_LENGTH: f32 = 8.;
const ARC: f32 = 8.;
/// `ide.balloon.shadow.size`: the room around the balloon for its shadow.
const SHADOW_SIZE: f32 = 24.;
/// `ScreenUtil.moveToFit`'s padding inside the window (`BalloonPopupBuilderImpl`'s container
/// insets).
const FIT_PADDING: f32 = 2.;
/// The icon's size, and `(int)(JLabel.getIconTextGap() * 1.5)`.
const ICON_SIZE: f32 = 16.;
const ICON_GAP: f32 = 6.;
/// `BalloonImpl.getUpdatedBounds`: the pointer at most this far below the balloon's top.
const MAX_POINTER_OFFSET: i32 = 20;
/// `IdeTooltipManager`: text wider than this share of the window wraps.
const MAX_WIDTH_SHARE: f32 = 0.8;
/// The fade-in and fade-out (`BalloonPopupBuilderImpl`'s 500 ms animation cycle, in 8 frames).
const FADE_FRAMES: u32 = 8;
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
    /// The shadow image, made once (`ShadowBorderPainter.createShadow`).
    shadow: RefCell<Option<(f32, Option<(Arc<RenderImage>, i32, i32)>)>>,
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
            shadow: RefCell::default(),
        });
        // Fades in: 0/8 to 7/8, then opaque.
        cx.spawn(async move |this, cx| {
            for frame in 1..=FADE_FRAMES {
                cx.background_executor().timer(FADE_CYCLE / FADE_FRAMES).await;
                let going = this
                    .update(cx, |this, cx| {
                        let Some(shown) = this.shown.as_mut().filter(|shown| shown.generation == generation && !shown.hiding) else {
                            return false;
                        };
                        shown.opacity = frame as f32 / FADE_FRAMES as f32;
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !going {
                    return;
                }
            }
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
        cx.spawn(async move |this, cx| {
            for frame in (0..FADE_FRAMES).rev() {
                cx.background_executor().timer(FADE_CYCLE / FADE_FRAMES).await;
                let going = this
                    .update(cx, |this, cx| {
                        let Some(shown) = this.shown.as_mut().filter(|shown| shown.generation == generation) else { return false };
                        shown.opacity = shown.opacity.min(from).min(frame as f32 / FADE_FRAMES as f32);
                        if frame == 0 {
                            this.shown = None;
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !going {
                    return;
                }
            }
        })
        .detach();
    }

    /// A mouse press in the window (`BalloonImpl`'s AWT listener): outside the balloon, after its
    /// first moments, it hides; inside, a middle click or a Shift-click hides it.
    pub fn mouse_down(&mut self, position: Point<Pixels>, button: gpui::MouseButton, shift: bool, cx: &mut Context<Self>) {
        let Some(shown) = self.shown.as_ref().filter(|shown| !shown.hiding) else { return };
        let inside = shown.shape.borrow().is_some_and(|bounds| bounds.contains(&position));
        let close_inside = button == gpui::MouseButton::Middle || button == gpui::MouseButton::Left && shift;
        if inside && close_inside || !inside && shown.since.elapsed() >= CLICK_GUARD {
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

/// A balloon's place in the window, without its shadow.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    x: f32,
    y: f32,
    width: f32,
    /// Where its pointer is, and the tip from the balloon's origin.
    pointer: Option<(BalloonPosition, f32, f32)>,
}

/// `BalloonImpl.show`: where the balloon for `target` goes in a window of the size `window`. Its content is `width` wide and
/// `height` high without the pointer's room.
fn place(target: BalloonPlace, width: f32, height: f32, window: (f32, f32)) -> Place {
    use BalloonPosition::{AtLeft, AtRight};
    let (tx, ty) = (f32::from(target.point.x), f32::from(target.point.y));
    // `ScreenUtil.moveToFit`: the balloon and its shadow kept inside the window.
    let fit = |at: f32, length: f32, room: f32| (at.min(room - FIT_PADDING - SHADOW_SIZE - length)).max(SHADOW_SIZE + FIT_PADDING);
    let with_pointer = width + POINTER_LENGTH;
    // `getUpdatedBounds`: the tip half the height down, at most 20 (`myPointerShiftedToStart`).
    let y = fit(ty - ((height as i32) / 2).min(MAX_POINTER_OFFSET) as f32, height, window.1);
    let unfitted = |position| if position == AtLeft { tx - with_pointer } else { tx };
    let pointed = |position| {
        let x = fit(unfitted(position), with_pointer, window.0);
        // `isOkToHavePointer`: the point outside of the balloon, near enough, and away from the corners.
        let inside = x < tx && tx < x + with_pointer && y < ty && ty < y + height;
        let distance = if position == AtLeft { tx - (x + width) } else { x + POINTER_LENGTH - tx };
        let near = (POINTER_LENGTH - 1. ..=2. * POINTER_LENGTH).contains(&distance);
        let (from, to) = (ty - POINTER_WIDTH / 2., ty + POINTER_WIDTH / 2.);
        let along = y + ARC - 1. <= from && to <= y + height - ARC + 1.;
        let tip = if position == AtLeft { (tx - x).max(with_pointer) } else { 0. };
        (!inside && near && along).then_some(Place { x, y, width: with_pointer, pointer: Some((position, tip, ty - y)) })
    };
    // How much of the balloon with its shadow is in the window on a side. (The ones above and below aren't tried.)
    let shown = |position| {
        let x = unfitted(position) - SHADOW_SIZE;
        (x + with_pointer + 2. * SHADOW_SIZE).min(window.0) - x.max(FIT_PADDING)
    };
    target
        .position
        .and_then(|position| {
            pointed(position).or_else(|| {
                let other = if position == AtLeft { AtRight } else { AtLeft };
                if shown(other) > shown(position) { pointed(other) } else { None }
            })
        })
        .unwrap_or_else(|| {
            let centered = |at: f32, length: f32| at - (length as i32 / 2) as f32;
            Place { x: fit(centered(tx, width), width, window.0), y: fit(centered(ty, height), height, window.1), width, pointer: None }
        })
}

/// `BalloonImpl.Position.AT_RIGHT`'s and `AT_LEFT`'s shape (`Shaper`), its corners quadratic curves, the pointer
/// on the left or right edge; or, without a pointer, `RoundRectangle2D`.
/// `(x, y)` is the content rectangle's origin.
fn shape(x: f32, y: f32, width: f32, height: f32, pointer: Option<(BalloonPosition, f32, f32)>) -> Vec<Segment> {
    let p = |px: f32, py: f32| (x + px, y + py);
    let (w, h) = (width, height);
    match pointer {
        Some((BalloonPosition::AtLeft, tip, py)) => {
            let r = w - 1. - POINTER_LENGTH;
            vec![
                Segment::Move(p(tip, py).0, p(tip, py).1),
                Segment::Line(p(r, py + POINTER_WIDTH / 2.).0, p(r, py + POINTER_WIDTH / 2.).1),
                Segment::Line(p(r, h - 1. - ARC).0, p(r, h - 1. - ARC).1),
                quad(p(r, h - 1. - ARC), p(r, h - 1.), p(r - ARC, h - 1.)),
                Segment::Line(p(ARC, h - 1.).0, p(ARC, h - 1.).1),
                quad(p(ARC, h - 1.), p(0., h - 1.), p(0., h - 1. - ARC)),
                Segment::Line(p(0., ARC).0, p(0., ARC).1),
                quad(p(0., ARC), p(0., 0.), p(ARC, 0.)),
                Segment::Line(p(r - ARC, 0.).0, p(r - ARC, 0.).1),
                quad(p(r - ARC, 0.), p(r, 0.), p(r, ARC)),
                Segment::Line(p(r, py - POINTER_WIDTH / 2.).0, p(r, py - POINTER_WIDTH / 2.).1),
                Segment::Close,
            ]
        }
        Some((BalloonPosition::AtRight, _, py)) => {
            let l = POINTER_LENGTH;
            vec![
                Segment::Move(p(0., py).0, p(0., py).1),
                Segment::Line(p(l, py - POINTER_WIDTH / 2.).0, p(l, py - POINTER_WIDTH / 2.).1),
                Segment::Line(p(l, ARC).0, p(l, ARC).1),
                quad(p(l, ARC), p(l, 0.), p(l + ARC, 0.)),
                Segment::Line(p(w - 1. - ARC, 0.).0, p(w - 1. - ARC, 0.).1),
                quad(p(w - 1. - ARC, 0.), p(w - 1., 0.), p(w - 1., ARC)),
                Segment::Line(p(w - 1., h - 1. - ARC).0, p(w - 1., h - 1. - ARC).1),
                quad(p(w - 1., h - 1. - ARC), p(w - 1., h - 1.), p(w - 1. - ARC, h - 1.)),
                Segment::Line(p(l + ARC, h - 1.).0, p(l + ARC, h - 1.).1),
                quad(p(l + ARC, h - 1.), p(l, h - 1.), p(l, h - 1. - ARC)),
                Segment::Line(p(l, py + POINTER_WIDTH / 2.).0, p(l, py + POINTER_WIDTH / 2.).1),
                Segment::Close,
            ]
        }
        // `RoundRectangle2D` (x, y, w - 1, h - 1) with an arc of twice the radius.
        None => java2d::round_rectangle(x, y, w - 1., h - 1., 2. * ARC, 2. * ARC),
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

        // The message, wrapped; a line with inline code laid out as one row of text and chips;
        // the links on lines of their own under it.
        let measure = |text: &str| f32::from(crate::text_metrics::java_string_width(text, &font, size, window));
        let mut rows: Vec<Row> = Vec::new();
        let mut y = 0.;
        let code_style = CodeStyle::new(fill, window, cx);
        for line in shown.text.split('\n').filter(|_| !shown.text.is_empty()) {
            if line.contains("<code>") {
                let row = code_row(line, y, &font, size, foreground, &metrics, &code_style, window, cx);
                y += row.height();
                rows.push(row);
            } else {
                let run = Run { wide: wrapped_text::is_wide(&shown.text), ..Run::new(line.to_owned(), font.clone(), foreground) };
                let lines = wrapped_text::layout(&[run], max_width, size, true, window, cx);
                let height = wrapped_text::height(&lines);
                rows.push(Row::Text { top: y, lines, height });
                y += height;
            }
        }
        let mut text_width = rows.iter().map(|row| row.width(&measure)).fold(0., f32::max);
        let mut text_height = y;
        let link_sizes: Vec<(f32, f32)> = shown.links.iter().map(|link| LinkLabel::size(&link.text, false, window, cx)).collect();
        let links_y = text_height;
        let line_height = metrics.height as f32;
        for (link, (width, _)) in shown.links.iter().zip(&link_sizes) {
            text_width = text_width.max(measure(&link.prefix) + width + measure(&link.suffix));
            text_height += line_height;
        }
        let text_width = text_width.ceil();
        // `createHtmlTextBalloonBuilder`: the icon at the top left, the text after one and a half of
        // a label's icon gaps.
        let icon_room = if shown.icon.is_some() { ICON_SIZE + ICON_GAP } else { 0. };
        let text_height = if shown.icon.is_some() { text_height.max(ICON_SIZE) } else { text_height };

        // The content rectangle, without the pointer's room.
        let width = BORDER_LEFT + PADDING_X + icon_room + text_width + PADDING_X + BORDER_RIGHT;
        let height = BORDER_TOP + PADDING_Y + text_height + PADDING_Y + BORDER_BOTTOM;
        let Place { x, y, width, pointer } = place(target, width, height, (f32::from(viewport.width), f32::from(viewport.height)));

        let component_width = width + 2. * SHADOW_SIZE;
        let component_height = height + 2. * SHADOW_SIZE;
        let segments = shape(SHADOW_SIZE, SHADOW_SIZE, width, height, pointer);
        let paint = Paint { fill: Some(fill), stroke: Some(Stroke::new(border, 1.)), normalize: crate::java2d::StrokeControl::Normalize };
        let scale = window.scale_factor();
        let shadow = {
            let mut cached = shown.shadow.borrow_mut();
            if cached.as_ref().is_none_or(|(cached_scale, _)| *cached_scale != scale) {
                let image = java2d::render_path(&segments, paint, component_width, component_height, scale, cx)
                    .and_then(|image| crate::balloon::shadow_image(&image, (SHADOW_SIZE / 2.) as i32));
                *cached = Some((scale, image));
            }
            cached.as_ref().and_then(|(_, image)| image.clone())
        };
        let origin = point(px(x - SHADOW_SIZE), px(y - SHADOW_SIZE));
        *shown.shape.borrow_mut() = Some(gpui::Bounds::new(point(px(x), px(y)), gpui::size(px(width), px(height))));

        let pointer_room = if matches!(pointer, Some((BalloonPosition::AtRight, ..))) { POINTER_LENGTH } else { 0. };
        let icon_x = pointer_room + BORDER_LEFT + PADDING_X;
        let text_x = icon_x + icon_room;
        let text_y = BORDER_TOP + PADDING_Y;
        // The text's pane takes the mouse; the balloon around it doesn't (`setBlockClicksThroughBalloon` is off).
        let mut content =
            div().absolute().left(px(SHADOW_SIZE + text_x)).top(px(SHADOW_SIZE + text_y)).w(px(text_width)).h(px(text_height)).occlude();
        for row in &rows {
            content = row.render(content, &metrics, size, &code_style, cx);
        }

        let icon = shown
            .icon
            .clone()
            .map(|icon| div().absolute().left(px(SHADOW_SIZE + icon_x)).top(px(SHADOW_SIZE + text_y)).child(crate::icon(icon)));
        for (index, (link, (link_width, _))) in shown.links.iter().zip(&link_sizes).enumerate() {
            let run = link.run.clone();
            let this = cx.weak_entity();
            let y = links_y + index as f32 * line_height;
            let plain = |x: f32, text: &SharedString| {
                div()
                    .absolute()
                    .left(px(x))
                    .top(metrics.top_for_baseline(y as i32 + metrics.ascent))
                    .whitespace_nowrap()
                    .text_size(size)
                    .line_height(metrics.line_height())
                    .text_color(foreground)
                    .child(text.clone())
            };
            let link_x = measure(&link.prefix);
            if !link.prefix.is_empty() {
                content = content.child(plain(0., &link.prefix));
            }
            content = content.child(div().absolute().left(px(link_x)).top(px(y)).child(
                LinkLabel::new(("tool-window-balloon-link", index), link.text.clone()).html().color(link_color).on_click(
                    move |_, window, cx| {
                        // `BalloonHyperlinkListener`: the balloon hides, then the link runs.
                        this.update(cx, |this, cx| this.hide(cx)).ok();
                        run(window, cx);
                    },
                ),
            ));
            if !link.suffix.is_empty() {
                content = content.child(plain(link_x + link_width, &link.suffix));
            }
        }

        let shape_layer = canvas(
            move |_, _, _| {},
            move |bounds, _, window, cx| {
                if let Some((shadow, dx, dy)) = &shadow {
                    // In device pixels from the component's origin, drawn unscaled.
                    let size = shadow.size(0);
                    let shadow_bounds = gpui::Bounds::new(
                        point(bounds.origin.x + px(*dx as f32 / scale), bounds.origin.y + px(*dy as f32 / scale)),
                        gpui::size(px(i32::from(size.width) as f32 / scale), px(i32::from(size.height) as f32 / scale)),
                    );
                    window.paint_image(shadow_bounds, shadow_bounds, Default::default(), shadow.clone(), 0, false).ok();
                }
                let segments =
                    shape(f32::from(bounds.origin.x) + SHADOW_SIZE, f32::from(bounds.origin.y) + SHADOW_SIZE, width, height, pointer);
                java2d::paint_path(&segments, paint, bounds, window, cx);
            },
        )
        .absolute()
        .size_full();

        gpui::deferred(
            gpui::anchored().position(origin).child(
                div()
                    .relative()
                    .w(px(component_width))
                    .h(px(component_height))
                    .opacity(shown.opacity)
                    .child(shape_layer)
                    // What is under it gets the mouse, but not to show its cursor.
                    .child(div().absolute().left(px(SHADOW_SIZE)).top(px(SHADOW_SIZE)).w(px(width)).h(px(height)).cursor_default())
                    .children(icon)
                    .child(content),
            ),
        )
        .with_priority(1)
        .into_any_element()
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

    fn width(&self, measure: &impl Fn(&str) -> f32) -> f32 {
        match self {
            Row::Text { lines, .. } => {
                lines.iter().map(|line| line.pieces.last().map_or(0., |piece| piece.x + measure(&piece.text))).fold(0., f32::max)
            }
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

    const WINDOW: (f32, f32) = (1200., 800.);

    fn at(x: f32, y: f32, position: Option<BalloonPosition>) -> Place {
        place(BalloonPlace { point: point(px(x), px(y)), position }, 200., 60., WINDOW)
    }

    #[test]
    fn a_balloon_goes_to_the_side_with_room() {
        // A button on the left bar asks for the left, one on the right bar for the right.
        let left = at(35., 400., Some(BalloonPosition::AtLeft));
        assert_eq!(left, Place { x: 35., y: 380., width: 208., pointer: Some((BalloonPosition::AtRight, 0., 20.)) });
        let right = at(1166., 400., Some(BalloonPosition::AtRight));
        assert_eq!(right, Place { x: 958., y: 380., width: 208., pointer: Some((BalloonPosition::AtLeft, 208., 20.)) });
    }

    #[test]
    fn a_balloon_that_cannot_point_lies_over_the_point() {
        // At the frame's very edge (the More button of the right bar) and near the bottom.
        assert_eq!(at(1200., 400., Some(BalloonPosition::AtLeft)), Place { x: 974., y: 370., width: 200., pointer: None });
        assert_eq!(at(35., 790., Some(BalloonPosition::AtLeft)).pointer, None);
        assert_eq!(at(600., 770., None), Place { x: 500., y: 714., width: 200., pointer: None });
    }
}
