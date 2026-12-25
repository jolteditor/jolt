// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorMarkupModelImpl.kt (MyErrorPanel)
// - platform/platform-impl/src/com/intellij/util/ui/ButtonlessScrollBarUI.java

//! The editor's vertical scroll bar, which also carries the error stripe (`MyErrorPanel`, a
//! `ButtonlessScrollBarUI`): an 18px strip over the right edge of the text whose thumb is always
//! painted, bright while the text scrolls and then fading to a resting color.
//! - Overlay style: a 7px capsule around x = 11 that fades 700ms after a scroll over 300ms and
//!   widens to 10px while the pointer is over the bright strip.
//! - Legacy style: a fixed 8px pill (10px with its outline) that fades 250ms after a scroll over
//!   about 450ms and stays bright while the pointer is over it.
//!
//! It marks the highlighters that have an error stripe color (`drawErrorStripeMarkers`), such as
//! a comparison's changes and problems.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, BorderStyle, Bounds, Context, DispatchPhase, EventEmitter, Hsla, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement, Pixels, Point, Render, Styled, Window, canvas, div, point, px, quad, size,
};
use jolt_ui::animator::Animator;
use jolt_ui::scrollbar::{self, ScrollRange, Style};
use jolt_ui::{ActiveTheme, hsla};

use crate::settings::CodeEditingSettings;

/// `getThickness()`: `Editor.scrollBarWidth`, the thin gap and the least mark height.
pub fn width(cx: &App) -> Pixels {
    px(SCROLLBAR_WIDTH + THIN_GAP + min_mark_height(cx))
}

/// `maxStripeSize`.
const MAX_STRIPE_SIZE: u32 = 4;

/// `errorStripeMarkMinHeight` (`DaemonCodeAnalyzerSettings`): the least mark height, and the thin marks' width.
pub(crate) fn min_mark_height(cx: &App) -> f32 {
    CodeEditingSettings::get(cx).mark_height.min(MAX_STRIPE_SIZE) as f32
}

/// `min(width / 2, 7)` at rest and `maxMacThumbWidth` (10) fully expanded.
const THUMB_WIDTH: f32 = 7.;
const THUMB_WIDTH_MAX: f32 = 10.;
/// `thinGap` and `SCROLLBAR_WIDTH`: the wide marks start past the thin column and its gap.
const THIN_GAP: f32 = 2.;
const SCROLLBAR_WIDTH: f32 = 14.;

/// A mark in the stripe: a highlighter's range of the editor's content, from the top of its first
/// line to the top of its last, in its color (`getErrorStripeMarkColor`); thin marks keep to the
/// thin column (`isThinErrorStripeMark`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StripeMark {
    pub top: f32,
    pub bottom: f32,
    pub color: Hsla,
    pub thin: bool,
    pub layer: i32,
}

type ScrollTo = Rc<dyn Fn(Pixels, &mut Window, &mut App)>;

/// Collect timer updates independently of paints when the display link stops.
#[cfg(feature = "debug-port")]
#[derive(Default)]
pub struct AnimationTrace {
    pub steps: Vec<(std::time::Instant, gpui::EntityId, &'static str, usize)>,
    pub lost: u64,
}

#[cfg(feature = "debug-port")]
impl gpui::Global for AnimationTrace {}

#[cfg(feature = "debug-port")]
fn record_step(cx: &mut Context<ErrorStripe>, part: &'static str, frame: usize) {
    if cx.has_global::<AnimationTrace>() {
        let id = cx.entity_id();
        let trace = cx.global_mut::<AnimationTrace>();
        if trace.steps.len() < 4096 {
            trace.steps.push((std::time::Instant::now(), id, part, frame));
        } else {
            trace.lost += 1;
        }
    }
}

pub struct ErrorStripe {
    range: Rc<Cell<ScrollRange>>,
    /// The page increment for a scroll position and direction (`EditorScrollableIncrementProvider`).
    block: Rc<dyn Fn(ScrollRange, bool) -> Pixels>,
    scroll_to: ScrollTo,
    /// `macScrollbarFadeLevel`: 0 bright, 1 resting.
    fade: f32,
    fade_epoch: usize,
    /// The expand animator's level: 0 at rest, 1 widest.
    expand: f32,
    expand_epoch: usize,
    mouse_over: bool,
    /// The pointer is over the thumb's rows (the legacy style's hover).
    over_thumb: bool,
    drag: Option<f32>,
    paging: Option<(bool, Point<Pixels>)>,
    paging_scroll: Option<Pixels>,
    /// Where the button went down, until it moves.
    pressed: Option<Point<Pixels>>,
    last: Rc<Cell<(Pixels, Bounds<Pixels>)>>,
    /// The marks, by layer, lowest first, then by offset, and whether the stripe is on the editor's left.
    marks: Rc<Vec<StripeMark>>,
    mirrored: bool,
    /// The scheme of its colors, if not the editors'.
    scheme: Option<std::sync::Arc<jolt_theme::EditorColorsScheme>>,
}

/// A click in the stripe, this far from its top (`mouseClicked`).
pub struct StripeClicked(pub f32);

impl EventEmitter<StripeClicked> for ErrorStripe {}

/// How far the mouse may move in a click.
const CLICK_SLOP: f32 = 2.;

impl ErrorStripe {
    pub fn set_scheme(&mut self, scheme: std::sync::Arc<jolt_theme::EditorColorsScheme>, cx: &mut Context<Self>) {
        self.scheme = Some(scheme);
        cx.notify();
    }

    pub fn new(block: impl Fn(ScrollRange, bool) -> Pixels + 'static, scroll_to: impl Fn(Pixels, &mut Window, &mut App) + 'static) -> Self {
        Self {
            range: Rc::new(Cell::new(ScrollRange::default())),
            block: Rc::new(block),
            scroll_to: Rc::new(scroll_to),
            fade: 1.,
            fade_epoch: 0,
            expand: 0.,
            expand_epoch: 0,
            mouse_over: false,
            over_thumb: false,
            drag: None,
            paging: None,
            paging_scroll: None,
            pressed: None,
            last: Rc::new(Cell::new((px(-1.), Bounds::default()))),
            marks: Rc::default(),
            mirrored: false,
            scheme: None,
        }
    }

    /// The marks to paint, and whether the stripe is on the editor's left (`isMirrored`).
    pub fn set_marks(&mut self, mut marks: Vec<StripeMark>, mirrored: bool, cx: &mut Context<Self>) {
        marks.sort_by_key(|mark| mark.layer);
        if *self.marks != marks || self.mirrored != mirrored {
            self.marks = Rc::new(marks);
            self.mirrored = mirrored;
            cx.notify();
        }
    }

    pub fn range(&self) -> Rc<Cell<ScrollRange>> {
        self.range.clone()
    }

    /// Where it painted last.
    pub fn bounds(&self) -> Bounds<Pixels> {
        self.last.get().1
    }

    /// The place in the content of one in the stripe (`yPositionToOffset`).
    pub fn content_y(&self, y: f32) -> f32 {
        let (y, target, source) = (y.max(0.), f32::from(self.bounds().size.height), f32::from(self.range.get().content));
        if source < target { y } else { ((y / target).min(1.) * source).trunc() }
    }

    /// `offsetsToYPositions`: where a mark is in the stripe, before it gets its least height.
    pub fn mark_range(&self, mark: &StripeMark) -> (f32, f32) {
        mark_range(mark, f32::from(self.bounds().size.height), f32::from(self.range.get().content))
    }

    /// `startMacScrollbarFadeout(false)`: bright at once, then fading after 700ms unless the
    /// pointer is over the strip or the thumb is held.
    pub fn brighten(&mut self, cx: &mut Context<Self>) {
        self.fade = 0.;
        if scrollbar::style(cx) == Style::Legacy {
            self.restart_regular_animator(cx);
        } else {
            self.schedule_fade(cx);
        }
        cx.notify();
    }

    /// The legacy style's "regular thumb animator": 14 frames 50ms apart; the hover colors for the
    /// first 5, then `shift = (int)(20 * (1 - (frame - 4) / 10))` of 20. It holds while the pointer
    /// is over the thumb or the thumb is held.
    fn restart_regular_animator(&mut self, cx: &mut Context<Self>) {
        self.fade_epoch += 1;
        let epoch = self.fade_epoch;
        self.fade = 0.;
        if self.over_thumb || self.drag.is_some() {
            return;
        }
        // ButtonlessScrollBarUI.initRegularThumbAnimator uses FRAMES_COUNT * 50 ms.
        const FRAMES_COUNT: usize = 10 + 4;
        const REGULAR: Animator = Animator::new(FRAMES_COUNT, FRAMES_COUNT as u64 * 50);
        cx.spawn(async move |this, cx| {
            let started = cx.background_executor().now();
            let mut previous = None;
            while let Some(frame) = REGULAR.frame(cx.background_executor().now() - started) {
                if previous != Some(frame) {
                    let more = this
                        .update(cx, |this, cx| {
                            if this.fade_epoch != epoch {
                                return false;
                            }
                            #[cfg(feature = "debug-port")]
                            record_step(cx, "regular", frame);
                            let shift = regular_shift(frame as i32);
                            this.fade = 1. - shift as f32 / 20.;
                            cx.notify();
                            true
                        })
                        .unwrap_or(false);
                    if !more {
                        return;
                    }
                    previous = Some(frame);
                }
                cx.background_executor().timer(REGULAR.interval()).await;
            }
        })
        .detach();
    }

    /// The pointer moved over the editor: a bright thumb whose fade has not begun stays bright.
    pub fn pane_mouse_moved(&mut self, cx: &mut Context<Self>) {
        if self.fade == 0. && scrollbar::style(cx) == Style::Overlay {
            self.schedule_fade(cx);
        }
    }

    fn schedule_fade(&mut self, cx: &mut Context<Self>) {
        self.fade_epoch += 1;
        let epoch = self.fade_epoch;
        if self.mouse_over || self.drag.is_some() {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(700)).await;
            // The fade animator: 30 frames over 300ms, ending on the last frame short of 1.
            for frame in 1..30 {
                let more = this
                    .update(cx, |this, cx| {
                        if this.fade_epoch != epoch {
                            return false;
                        }
                        #[cfg(feature = "debug-port")]
                        record_step(cx, "fade", frame as usize);
                        this.fade = frame as f32 / 30.;
                        if frame == 29 {
                            // Hidden: the thumb is back to its resting width.
                            this.expand = 0.;
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !more {
                    return;
                }
                cx.background_executor().timer(Duration::from_millis(10)).await;
            }
        })
        .detach();
    }

    /// `mouseEntered`/`mouseExited`: entering a bright strip widens the thumb (10 frames over
    /// 200ms, unchanged for the first half); leaving lets it fade.
    fn hover(&mut self, over: bool, cx: &mut Context<Self>) {
        if scrollbar::style(cx) == Style::Legacy {
            return;
        }
        if self.mouse_over == over {
            return;
        }
        if over {
            if self.fade != 0. {
                return;
            }
            self.mouse_over = true;
            self.fade_epoch += 1;
            if self.expand == 0. {
                self.expand_epoch += 1;
                let epoch = self.expand_epoch;
                cx.spawn(async move |this, cx| {
                    for frame in 1..=10 {
                        cx.background_executor().timer(Duration::from_millis(20)).await;
                        let more = this
                            .update(cx, |this, cx| {
                                if this.expand_epoch != epoch {
                                    return false;
                                }
                                #[cfg(feature = "debug-port")]
                                record_step(cx, "expand", frame as usize);
                                this.expand = (frame as f32 - 5.).max(0.) / 5.;
                                cx.notify();
                                true
                            })
                            .unwrap_or(false);
                        if !more {
                            return;
                        }
                    }
                })
                .detach();
            }
        } else {
            self.mouse_over = false;
            self.schedule_fade(cx);
        }
    }

    /// Legacy style: the thumb shows the hover colors while the pointer is over its rows, and the
    /// animator starts over when it leaves.
    fn thumb_hover(&mut self, over: bool, cx: &mut Context<Self>) {
        if scrollbar::style(cx) != Style::Legacy || self.over_thumb == over {
            return;
        }
        self.over_thumb = over;
        if over {
            self.fade_epoch += 1;
            self.fade = 0.;
            cx.notify();
        } else {
            self.restart_regular_animator(cx);
        }
    }

    fn mouse_down(&mut self, position: Point<Pixels>, geometry: &Geometry, window: &mut Window, cx: &mut Context<Self>) {
        match geometry.thumb {
            Some(thumb) if thumb.contains(&position) => self.drag = Some(f32::from(position.y - thumb.origin.y)),
            thumb => {
                // A press on the track pages toward it, repeating (macOS "jump to the next page").
                let reversed = match thumb {
                    Some(thumb) => position.y < thumb.origin.y,
                    None => position.y < geometry.track.center().y,
                };
                self.page(reversed, window, cx);
                self.paging = Some((reversed, position));
                self.start_paging_timer(cx);
            }
        }
    }

    fn page(&self, reversed: bool, window: &mut Window, cx: &mut App) {
        let range = self.range.get();
        let delta = (self.block)(range, reversed);
        let target = if reversed { range.offset - delta } else { range.offset + delta };
        let target = target.clamp(px(0.), range.max_offset());
        if target != range.offset {
            (self.scroll_to)(target, window, cx);
        }
    }

    fn start_paging_timer(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let mut delay = 300;
            loop {
                cx.background_executor().timer(Duration::from_millis(delay)).await;
                delay = 60;
                let more = this
                    .update(cx, |this, cx| {
                        let Some((reversed, mouse)) = this.paging else { return false };
                        let geometry = Geometry::new(this.last.get().1, this.range.get(), this.expand, scrollbar::style(cx), this.mirrored);
                        let Some(thumb) = geometry.thumb else { return false };
                        let past = if reversed { mouse.y < thumb.origin.y } else { mouse.y > thumb.bottom() };
                        if past {
                            let range = this.range.get();
                            let delta = (this.block)(range, reversed);
                            let target = if reversed { range.offset - delta } else { range.offset + delta };
                            this.paging_scroll = Some(target.clamp(px(0.), range.max_offset()));
                            cx.notify();
                        }
                        past
                    })
                    .unwrap_or(false);
                if !more {
                    break;
                }
            }
        })
        .detach();
    }

    fn drag_to(&mut self, position: Point<Pixels>, geometry: &Geometry, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(offset), Some(thumb)) = (self.drag, geometry.thumb) else { return };
        let track = geometry.track;
        let thumb_max = f32::from(track.size.height - thumb.size.height);
        let pos = (f32::from(position.y - track.origin.y) - offset).clamp(0., thumb_max);
        let range = self.range.get();
        let value_max = f32::from(range.max_offset());
        // `BasicScrollBarUI.TrackListener`: the end of the track is the end of the range.
        let value = if pos >= thumb_max { value_max } else { (pos / thumb_max * value_max).round() };
        self.brighten(cx);
        (self.scroll_to)(px(value), window, cx);
    }
}

#[derive(Clone, Copy)]
struct Geometry {
    track: Bounds<Pixels>,
    thumb: Option<Bounds<Pixels>>,
    /// The thumb's fill: centered on the wide marks column, `W` wide.
    fill: Option<Bounds<Pixels>>,
}

impl Geometry {
    /// `BasicScrollBarUI.layoutVScrollbar` with no buttons, then `getMacScrollBarBounds`.
    fn new(bounds: Bounds<Pixels>, range: ScrollRange, expand: f32, style: Style, mirrored: bool) -> Self {
        let track_h = f32::from(bounds.size.height);
        let content = f32::from(range.content);
        let extent = f32::from(range.viewport);
        let value = f32::from(range.offset);
        let thickness = f32::from(bounds.size.width);
        let min_mark = thickness - THIN_GAP - SCROLLBAR_WIDTH;
        let thumb = (content > 0.).then(|| {
            // `getMinimumThumbSize()`: twice the thickness.
            let height = ((track_h * extent / content) as i32 as f32).max(thickness * 2.);
            (height < track_h).then(|| {
                let y = if value < content - extent {
                    (0.5 + (track_h - height) * value / (content - extent)) as i32 as f32
                } else {
                    track_h - height
                };
                Bounds::new(point(bounds.origin.x, bounds.origin.y + px(y)), size(bounds.size.width, px(height)))
            })
        });
        let thumb = thumb.flatten();
        let fill = thumb.map(|thumb| {
            let (x, width) = match style {
                // `getMacScrollBarBounds`: centered on the wide marks, widening with the level.
                // Mirrored, painted through a mirror transform (`paintThumb`).
                Style::Overlay => {
                    let width = (THUMB_WIDTH + (expand * 7.) as i32 as f32).min(THUMB_WIDTH_MAX);
                    let x = THIN_GAP + min_mark + SCROLLBAR_WIDTH / 2. - (width as i32 / 2) as f32;
                    (if mirrored { thickness - x - width } else { x }, width)
                }
                // `doPaintThumb`: offset by the thin marks and 2 (`getThumbOffset`), at most 12 wide, centered
                // in the 14 left, less the painter's margin.
                // The offset is taken from the thumb's side away from the text: the left of a
                // right stripe (`Alignment.RIGHT`), the right of a left one.
                Style::Legacy => (if mirrored { 3. } else { min_mark + 2. + 3. }, 8.),
            };
            Bounds::new(point(bounds.origin.x + px(x), thumb.origin.y + px(2.)), size(px(width), thumb.size.height - px(4.)))
        });
        Self { track: bounds, thumb, fill }
    }
}

#[derive(Clone, Copy)]
struct Colors {
    thumb: Hsla,
    thumb_hovered: Hsla,
    border: Hsla,
    border_hovered: Hsla,
}

impl Render for ErrorStripe {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(target) = self.paging_scroll.take() {
            let scroll_to = self.scroll_to.clone();
            cx.defer_in(window, move |_, window, cx| scroll_to(target, window, cx));
        }
        let theme = cx.theme();
        // The editor color scheme's `ScrollBar.Mac` colors (`ColorKey.FUNCTION_KEY`).
        let color = |key: &str, dark: u32| {
            self.scheme
                .as_ref()
                .unwrap_or_else(|| theme.editor_scheme())
                .color(key)
                .map(hsla)
                .unwrap_or_else(|| hsla(jolt_theme::Color::rgba((dark >> 16) as u8, (dark >> 8) as u8, dark as u8, (dark >> 24) as u8)))
        };
        let colors = Colors {
            thumb: color("ScrollBar.Mac.thumbColor", 0x59808080),
            thumb_hovered: color("ScrollBar.Mac.hoverThumbColor", 0x8C808080),
            border: color("ScrollBar.Mac.thumbBorderColor", 0x59262626),
            border_hovered: color("ScrollBar.Mac.hoverThumbBorderColor", 0x8C262626),
        };
        let mixer = 1. - self.fade;
        let expand = self.expand;
        let style = scrollbar::style(cx);
        let entity = cx.entity();
        let range = self.range.clone();
        let last = self.last.clone();
        let (marks, mirrored) = (self.marks.clone(), self.mirrored);
        div().size_full().child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, cx| {
                    let range = range.get();
                    let geometry = Geometry::new(bounds, range, expand, style, mirrored);
                    // A scroll or a resize brightens the thumb (the adjustment and resize listeners).
                    let (last_offset, last_bounds) = last.get();
                    if last_offset != range.offset || last_bounds.size.height != bounds.size.height {
                        let first = last_offset < px(0.);
                        last.set((range.offset, bounds));
                        let entity = entity.clone();
                        // The first layout blinks the thumb too (`installUI`).
                        let _ = first;
                        cx.defer(move |cx| entity.update(cx, |this, cx| this.brighten(cx)));
                    }
                    // The marks under the thumb (`paintTrack`, `drawErrorStripeMarkers`).
                    paint_marks(&marks, mirrored, bounds, range, window);
                    // `paintMacThumb` through `ScrollBarPainter.Thumb`: the outline 1px around the
                    // fill unless it has the fill's color, both capsules, the colors mixed toward the hovered ones while bright.
                    if let Some(fill_bounds) = geometry.fill {
                        let fill = mix(colors.thumb, colors.thumb_hovered, mixer);
                        let border = mix(colors.border, colors.border_hovered, mixer);
                        let outline = Bounds::new(
                            point(fill_bounds.origin.x - px(1.), fill_bounds.origin.y - px(1.)),
                            size(fill_bounds.size.width + px(2.), fill_bounds.size.height + px(2.)),
                        );
                        window.paint_quad(gpui::fill(fill_bounds, fill).corner_radii(fill_bounds.size.width / 2.));
                        if border != fill {
                            window.paint_quad(quad(
                                outline,
                                outline.size.width / 2.,
                                gpui::transparent_black(),
                                px(1.),
                                border,
                                BorderStyle::Solid,
                            ));
                        }
                    }

                    let handler = entity.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                        if phase != DispatchPhase::Bubble {
                            return;
                        }
                        let geometry = Geometry::new(bounds, range, expand, style, mirrored);
                        handler.update(cx, |this, cx| {
                            let moved = |from: Point<Pixels>| (event.position - from).magnitude() > f64::from(CLICK_SLOP);
                            this.pressed = this.pressed.filter(|from| !moved(*from));
                            if this.drag.is_some() && event.pressed_button == Some(MouseButton::Left) {
                                this.drag_to(event.position, &geometry, window, cx);
                            } else {
                                if let Some((_, mouse)) = this.paging.as_mut() {
                                    *mouse = event.position;
                                }
                                this.hover(bounds.contains(&event.position), cx);
                                let on_thumb = geometry.thumb.is_some_and(|thumb| thumb.contains(&event.position));
                                this.thumb_hover(on_thumb, cx);
                            }
                        });
                    });
                    let handler = entity.clone();
                    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                        if phase != DispatchPhase::Bubble || event.button != MouseButton::Left || !bounds.contains(&event.position) {
                            return;
                        }
                        // The strip always takes the press (`alwaysPaintThumb` makes `contains` true).
                        let geometry = Geometry::new(bounds, range, expand, style, mirrored);
                        handler.update(cx, |this, cx| {
                            this.pressed = Some(event.position);
                            this.mouse_down(event.position, &geometry, window, cx);
                        });
                        cx.stop_propagation();
                    });
                    let handler = entity.clone();
                    window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                        if phase != DispatchPhase::Bubble {
                            return;
                        }
                        handler.update(cx, |this, cx| {
                            if this.pressed.take().is_some() && event.button == MouseButton::Left {
                                cx.emit(StripeClicked(f32::from(event.position.y - bounds.origin.y)));
                            }
                            let was_dragging = this.drag.take().is_some();
                            this.paging = None;
                            if was_dragging && !this.mouse_over {
                                this.schedule_fade(cx);
                            }
                        });
                    });
                },
            )
            .size_full(),
        )
    }
}

/// Each mark at its content's height, one to one while the content is shorter than the track and
/// scaled to it otherwise.
fn mark_range(mark: &StripeMark, target: f32, source: f32) -> (f32, f32) {
    let to_y = |y: f32| if source < target || source <= 0. { y.trunc() } else { (y / source * target).trunc() };
    let start = to_y(mark.top);
    (start, to_y(mark.bottom).max(start))
}

/// `drawSpot`: each mark at least as high as the thin marks are wide;
/// wide marks past the thin column (at the left when mirrored), thin ones in it, stretched when
/// short.
fn paint_marks(marks: &[StripeMark], mirrored: bool, bounds: Bounds<Pixels>, range: ScrollRange, window: &mut Window) {
    let target = f32::from(bounds.size.height).max(0.);
    let source = f32::from(range.content);
    let thickness = f32::from(bounds.size.width);
    let min_mark = thickness - THIN_GAP - SCROLLBAR_WIDTH;
    // How far the marks of a layer reach: among those that start together the first shows (`PositionedStripe`).
    let mut reached: Vec<((bool, i32), f32)> = Vec::new();
    for mark in marks {
        let (mut start, mut end) = mark_range(mark, target, source);
        if end - start < min_mark {
            end = start + min_mark;
        }
        let key = (mark.thin, mark.layer);
        match reached.iter_mut().find(|(known, _)| *known == key) {
            Some((_, last)) if end <= *last => continue,
            Some((_, last)) => *last = end,
            None => reached.push((key, end)),
        }
        let (x, width) = if mark.thin {
            if end - start < 6. {
                start -= 1.;
                end += end - start - 1.;
            }
            (if mirrored { thickness - min_mark } else { 0. }, min_mark)
        } else {
            (if mirrored { 0. } else { min_mark + THIN_GAP }, SCROLLBAR_WIDTH)
        };
        window.paint_quad(gpui::fill(
            Bounds::new(point(bounds.origin.x + px(x), bounds.origin.y + px(start)), size(px(width), px(end - start))),
            mark.color,
        ));
    }
}

/// `MixedColorProducer.produce`.
fn mix(first: Hsla, second: Hsla, mixer: f32) -> Hsla {
    if mixer <= 0. {
        return first;
    }
    if mixer >= 1. {
        return second;
    }
    let (a, b) = (first.to_rgb(), second.to_rgb());
    let channel = |x: f32, y: f32| {
        let (x, y) = ((x * 255.).round(), (y * 255.).round());
        (x + (mixer * (y - x)).round()) / 255.
    };
    gpui::Rgba { r: channel(a.r, b.r), g: channel(a.g, b.g), b: channel(a.b, b.b), a: channel(a.a, b.a) }.into()
}

/// The regular animator's color shift at a frame: Java's `shift *= 1 - (double) (frame - 4) / 10`
/// on an int, so the doubles' rounding leaves 1, not 2, on the last frame.
fn regular_shift(frame: i32) -> i32 {
    if frame <= 4 { 20 } else { (20. * (1. - f64::from(frame - 4) / 10.)) as i32 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regular_shift_rounds_as_java_does() {
        let shifts: Vec<i32> = (0..14).map(regular_shift).collect();
        assert_eq!(shifts, [20, 20, 20, 20, 20, 18, 16, 14, 12, 10, 8, 6, 3, 1]);
    }

    fn strip(height: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(0.), px(0.)), size(px(18.), px(height)))
    }

    #[test]
    fn resting_thumb_is_seven_wide_around_x_eleven() {
        let range = ScrollRange { content: px(2000.), viewport: px(500.), offset: px(0.) };
        let fill = Geometry::new(strip(500.), range, 0., Style::Overlay, false).fill.unwrap();
        assert_eq!(fill.origin.x, px(8.));
        assert_eq!(fill.size.width, px(7.));
        let wide = Geometry::new(strip(500.), range, 1., Style::Overlay, false).fill.unwrap();
        assert_eq!(wide.origin.x, px(6.));
        assert_eq!(wide.size.width, px(10.));
    }

    #[test]
    fn thumb_follows_the_range() {
        let range = ScrollRange { content: px(2000.), viewport: px(500.), offset: px(750.) };
        let thumb = Geometry::new(strip(500.), range, 0., Style::Overlay, false).thumb.unwrap();
        assert_eq!(thumb.size.height, px(125.));
        // (500 - 125) * 750 / 1500 = 187.5, rounded.
        assert_eq!(thumb.origin.y, px(188.));
    }
}
