// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaSliderUI.kt
// - platform/platform-impl/src/com/intellij/ui/dsl/builder/impl/RowImpl.kt (slider)

//! A horizontal slider (`JSlider` with `DarculaSliderUI`) with a tick and a label for each of its values.
//!
//! The thumb follows the mouse as it is dragged and goes to the value beside it when let go. A press left or right of it moves it
//! by one step, and further to the mouse while held. The arrow keys, Page Up and Page Down move it by one step, Home and End to
//! its ends.

use std::time::Duration;

use gpui::{
    App, Bounds, Context, EventEmitter, FocusHandle, Focusable, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, Point, Render, SharedString, Styled as _, Task, Window,
    canvas, div, point, px, size,
};

use crate::java2d::{Paint, Segment, Stroke, StrokeControl, paint_path};
use crate::text_metrics::java_string_width;
use crate::{ActiveTheme as _, FontMetrics};

/// `BasicSliderUI.getPreferredHorizontalSize`.
pub const WIDTH: f32 = 200.;
// `DarculaSliderUIThemes`.
const THUMB_HALF_WIDTH: f32 = 7.;
const THUMB_HEIGHT: f32 = 24.;
const ARC: f32 = 1.;
const TRACK_THICKNESS: f32 = 3.;
const FOCUS_BORDER: f32 = 3.;
const FOCUSED_THUMB_HALF_WIDTH: f32 = THUMB_HALF_WIDTH + FOCUS_BORDER;
const BORDER: f32 = 1.;
const THUMB_OVERHANG: f32 = 10.;
const TICK_TOP: f32 = 6.;
const TICK_BOTTOM: f32 = 2.;
const TICK_HEIGHT: f32 = 7.;
/// `getThumbSize`.
const THUMB_WIDTH: f32 = FOCUSED_THUMB_HALF_WIDTH * 2. + 1.;
/// `calculateTickRect`.
const TICK_Y: f32 = FOCUS_BORDER + THUMB_OVERHANG + TICK_TOP;
/// `calculateLabelRect`.
const LABEL_Y: f32 = TICK_Y + TICK_HEIGHT + TICK_BOTTOM;
/// `getBaseline`: the row's label is level with the track.
pub const BASELINE: i32 = (THUMB_OVERHANG + 2. * FOCUS_BORDER + BORDER) as i32;
/// How long after a press beside the thumb it moves on, and how often it then does.
const REPEAT_DELAY: Duration = Duration::from_millis(400);
const REPEAT_PERIOD: Duration = Duration::from_millis(200);

pub enum SliderEvent {
    /// The value changed, by the user.
    Changed(usize),
}

pub struct Slider {
    /// A label for each value, from 0.
    labels: Vec<SharedString>,
    value: usize,
    enabled: bool,
    focus: FocusHandle,
    /// Where the thumb is held, from its left edge, and where that edge is.
    drag: Option<(f32, f32)>,
    /// Where the mouse is held beside the thumb.
    held: Option<(f32, Task<()>)>,
    /// Where it was drawn last.
    origin: Point<Pixels>,
}

impl EventEmitter<SliderEvent> for Slider {}

impl Focusable for Slider {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Where the values are (`BasicSliderUI.trackRect`): its left and its width.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Track {
    x: f32,
    width: f32,
    last: usize,
}

impl Track {
    /// `calculateTrackBuffer`: the wider of the outer labels keeps half its width free at both sides.
    fn new(outer_labels: f32, last: usize) -> Self {
        let buffer = (outer_labels / 2.).trunc().max(FOCUSED_THUMB_HALF_WIDTH);
        Self { x: buffer, width: WIDTH - 2. * buffer, last }
    }

    /// `xPositionForValue`.
    fn position(self, value: usize) -> f32 {
        let x = self.x + (value as f32 * self.width / self.last.max(1) as f32).round();
        x.min(self.x + self.width - 1.)
    }

    /// `valueForXPosition`.
    fn value(self, x: f32) -> usize {
        ((x - self.x) * self.last as f32 / self.width).round().clamp(0., self.last as f32) as usize
    }
}

/// `getHPath`: the thumb with its left edge at `x`.
fn thumb_path(x: f32, y: f32) -> [Segment; 9] {
    let (x1, y1) = (x + FOCUS_BORDER, y + FOCUS_BORDER);
    let x2 = x1 + THUMB_WIDTH - FOCUS_BORDER * 2.;
    let x3 = THUMB_HALF_WIDTH + 1. + x1;
    let y2 = y1 + THUMB_OVERHANG;
    let y3 = y1 + THUMB_HEIGHT - FOCUS_BORDER * 2.;
    [
        Segment::Move(x1 + ARC, y1),
        Segment::Line(x2 - ARC, y1),
        Segment::Line(x2, y1 + ARC),
        Segment::Line(x2, y2),
        Segment::Line(x3, y3),
        Segment::Line(x1, y2),
        Segment::Line(x1, y1 + ARC),
        Segment::Line(x1 + ARC, y1),
        Segment::Close,
    ]
}

impl Slider {
    pub fn new(labels: Vec<SharedString>, value: usize, cx: &mut Context<Self>) -> Self {
        let value = value.min(labels.len().saturating_sub(1));
        let focus = cx.focus_handle();
        Self { labels, value, enabled: true, focus, drag: None, held: None, origin: Point::default() }
    }

    pub fn value(&self) -> usize {
        self.value
    }

    /// Sets the value without an event.
    pub fn set_value(&mut self, value: usize, cx: &mut Context<Self>) {
        self.value = value.min(self.last());
        cx.notify();
    }

    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.enabled != enabled {
            self.enabled = enabled;
            cx.notify();
        }
    }

    pub fn labels(&self) -> &[SharedString] {
        &self.labels
    }

    /// The preferred height: the thumb, the ticks and the labels.
    pub fn height(cx: &App) -> f32 {
        THUMB_HEIGHT + TICK_HEIGHT + Self::metrics(cx).height as f32
    }

    fn metrics(cx: &App) -> FontMetrics {
        let theme = cx.theme();
        FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx)
    }

    fn last(&self) -> usize {
        self.labels.len().saturating_sub(1)
    }

    fn label_width(&self, value: usize, window: &Window, cx: &App) -> f32 {
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        self.labels.get(value).map_or(0., |label| java_string_width(label, &font, theme.ui_font_size, window).into())
    }

    fn track(&self, window: &Window, cx: &App) -> Track {
        let outer = self.label_width(0, window, cx).max(self.label_width(self.last(), window, cx));
        Track::new(outer, self.last())
    }

    /// The thumb's left edge.
    fn thumb(&self, track: Track) -> f32 {
        self.drag.map_or_else(|| track.position(self.value) - FOCUSED_THUMB_HALF_WIDTH, |(_, x)| x)
    }

    fn change(&mut self, value: usize, cx: &mut Context<Self>) {
        let value = value.min(self.last());
        if self.value != value {
            self.value = value;
            cx.emit(SliderEvent::Changed(value));
        }
        cx.notify();
    }

    /// `scrollDueToClickInTrack` (`scrollByBlock`: a tenth of the range, at least one), if the mouse is beside the thumb. Whether
    /// it was.
    fn step_to(&mut self, x: f32, track: Track, cx: &mut Context<Self>) -> bool {
        let thumb = self.thumb(track);
        let block = (self.last() / 10).max(1);
        if x < thumb && self.value > 0 {
            self.change(self.value.saturating_sub(block), cx);
        } else if x > thumb + THUMB_WIDTH && self.value < self.last() {
            self.change(self.value + block, cx);
        } else {
            return false;
        }
        true
    }

    fn pressed(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.enabled {
            return;
        }
        window.focus(&self.focus, cx);
        let at = event.position - self.origin;
        let (x, y) = (f32::from(at.x), f32::from(at.y));
        let track = self.track(window, cx);
        let thumb = self.thumb(track);
        if (thumb..thumb + THUMB_WIDTH).contains(&x) && y < THUMB_HEIGHT {
            self.drag = Some((x - thumb, thumb));
        } else if self.step_to(x, track, cx) {
            let repeat = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(REPEAT_DELAY).await;
                while let Ok(true) =
                    this.update(cx, |this, cx| this.held.as_ref().is_some_and(|held| held.0 == x) && this.step_to(x, track, cx))
                {
                    cx.background_executor().timer(REPEAT_PERIOD).await;
                }
            });
            self.held = Some((x, repeat));
        }
        cx.notify();
    }

    fn dragged(&mut self, event: &MouseMoveEvent, window: &Window, cx: &mut Context<Self>) {
        let Some((offset, _)) = self.drag else { return };
        let track = self.track(window, cx);
        let ends = [0, self.last()].map(|value| track.position(value) - FOCUSED_THUMB_HALF_WIDTH);
        let x = (f32::from(event.position.x - self.origin.x) - offset).clamp(ends[0], ends[1]);
        self.drag = Some((offset, x));
        self.change(track.value(x + FOCUSED_THUMB_HALF_WIDTH), cx);
    }

    fn released(&mut self, cx: &mut Context<Self>) {
        if self.drag.take().is_some() | self.held.take().is_some() {
            cx.notify();
        }
    }

    fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if !self.enabled || event.keystroke.modifiers.modified() {
            return;
        }
        let block = (self.last() / 10).max(1);
        let value = match event.keystroke.key.as_str() {
            "left" | "down" => self.value.saturating_sub(1),
            "right" | "up" => self.value + 1,
            "pagedown" => self.value.saturating_sub(block),
            "pageup" => self.value + block,
            "home" => 0,
            "end" => self.last(),
            _ => return,
        };
        cx.stop_propagation();
        self.change(value, cx);
    }

    fn paint(&self, origin: Point<Pixels>, window: &mut Window, cx: &mut App) {
        let track = self.track(window, cx);
        let thumb = self.thumb(track);
        let focused = self.enabled && self.focus.is_focused(window) && window.is_window_active();
        let theme = cx.theme();
        let disabled = theme.color_or("Component.disabledBorderColor", 0x87AFDA);
        let own = |key: &str, default: u32| if self.enabled { theme.color_or(key, default) } else { disabled };
        let is_dark = theme.is_dark();
        let or = |light: u32, dark: u32| if is_dark { dark } else { light };
        let track_color = own("Slider.trackColor", or(0xC7C7C7, 0x666666));
        let tick_color = own("Slider.tickColor", or(0x999999, 0x808080));
        let button = match self.enabled {
            true => theme.color_or("Slider.buttonColor", or(0xFFFFFF, 0x9B9E9E)),
            false => theme.color_or("Panel.background", 0xF2F2F2),
        };
        let border = match focused {
            true => theme.color_chain(&["Component.focusedBorderColor", "Component.focusColor"], 0x87AFDA),
            false => own("Slider.buttonBorderColor", or(0xA6A6A6, 0x393D3F)),
        };
        let ring = focused.then(|| theme.color_or("Component.focusColor", 0x97C3F3));
        let (left, top) = (f32::from(origin.x), f32::from(origin.y));
        // `paintTrack`, both of the line's ends included.
        let y = FOCUS_BORDER + THUMB_OVERHANG - TRACK_THICKNESS;
        let line = Bounds::new(origin + point(px(track.x), px(y)), size(px(track.width + 1.), px(TRACK_THICKNESS)));
        window.paint_quad(gpui::fill(line, track_color));
        let clip = Bounds::new(origin, size(px(WIDTH), px(TICK_Y + TICK_HEIGHT + TICK_BOTTOM)));
        // `paintMajorTickForHorizSlider`.
        let ticks: Vec<Segment> = (0..=track.last)
            .flat_map(|value| {
                let x = left + track.position(value) + 1.;
                [Segment::Move(x, top + TICK_Y), Segment::Line(x, top + TICK_Y + TICK_HEIGHT)]
            })
            .collect();
        let stroke = |color, width, normalize| Paint { fill: None, stroke: Some(Stroke::new(color, width)), normalize };
        paint_path(&ticks, stroke(tick_color, BORDER, StrokeControl::Unsmoothed), clip, window, cx);
        // `paintThumb`, which the ring of the focus at the ends goes beyond.
        let path = thumb_path(left + thumb, top);
        let around = Bounds::new(origin + point(px(thumb - 1.), px(-1.)), size(px(THUMB_WIDTH + 2.), px(THUMB_HEIGHT + 4.)));
        if let Some(ring) = ring {
            paint_path(&path, stroke(ring, FOCUS_BORDER + BORDER, StrokeControl::Normalize), around, window, cx);
        }
        let shape = Paint { fill: Some(button), stroke: Some(Stroke::new(border, BORDER)), normalize: StrokeControl::Normalize };
        paint_path(&path, shape, around, window, cx);
    }
}

impl Render for Slider {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let track = self.track(window, cx);
        let metrics = Self::metrics(cx);
        let theme = cx.theme();
        let (text_size, color) = (theme.ui_font_size, theme.color_or("Label.foreground", 0xDFE1E5));
        let disabled = theme.color_or("Label.disabledForeground", 0x8C8C8C);
        let color = if self.enabled { color } else { disabled };
        let baseline = LABEL_Y as i32 + metrics.ascent;
        let labels: Vec<_> = self
            .labels
            .iter()
            .enumerate()
            .map(|(value, label)| {
                // `paintHorizontalLabel`: centered on the value by whole pixels.
                let x = track.position(value) - (self.label_width(value, window, cx) / 2.).trunc();
                crate::form::text_at(label.clone(), x, baseline, text_size, color, cx)
            })
            .collect();
        let this = cx.entity();
        div()
            .relative()
            .w(px(WIDTH))
            .h(px(Self::height(cx)))
            .track_focus(&self.focus.clone().tab_stop(self.enabled))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::pressed))
            .on_key_down(cx.listener(|this, event, _, cx| this.key(event, cx)))
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, cx| {
                        this.update(cx, |this, _| this.origin = bounds.origin);
                        let slider = this.clone();
                        window.on_mouse_event(move |event: &MouseMoveEvent, _, window, cx| {
                            slider.update(cx, |this, cx| this.dragged(event, window, cx));
                        });
                        let slider = this.clone();
                        window.on_mouse_event(move |event: &MouseUpEvent, _, _, cx| {
                            if event.button == MouseButton::Left {
                                slider.update(cx, |this, cx| this.released(cx));
                            }
                        });
                        this.update(cx, |this, cx| this.paint(bounds.origin, window, cx));
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .children(labels)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_and_places() {
        // The Diff & Merge page's: "Disable" is 45 wide.
        let track = Track::new(45., 4);
        assert_eq!(track, Track { x: 22., width: 156., last: 4 });
        assert_eq!([0, 1, 2, 3, 4].map(|value| track.position(value)), [22., 61., 100., 139., 177.]);
        assert_eq!([0., 41., 42., 125., 300.].map(|x| track.value(x)), [0, 0, 1, 3, 4]);
    }
}
