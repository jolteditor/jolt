// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaSliderUI.kt
// - platform/platform-impl/src/com/intellij/ui/dsl/builder/impl/RowImpl.kt (slider)

//! A slider (`JSlider` with `DarculaSliderUI`) over whole numbers, horizontal or vertical with the least at the bottom, or the
//! other way round ([`Slider::inverted`]). It can
//! have small and large ticks, and labels: numbers at the large ticks, or texts of its own. [`Slider::of_choices`] has a tick and
//! a text for each of a few choices.
//!
//! The thumb follows the mouse as it is dragged and goes to the value beside it when let go. A press beside it moves it by a tenth
//! of the range, and further to the mouse while held, as Page Up and Page Down do; the arrow keys move it by one, Home and End to
//! its ends.

use std::time::Duration;

use gpui::{
    App, Bounds, Context, EventEmitter, FocusHandle, Focusable, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, Point, Render, SharedString, Styled as _, Task, Window,
    canvas, div, point, px,
};

use crate::java2d::{Paint, Segment, Stroke, StrokeControl, paint_path};
use crate::text_metrics::java_string_width;
use crate::{ActiveTheme as _, FontMetrics};

/// `BasicSliderUI.getPreferredHorizontalSize`, and its vertical counterpart.
pub const LENGTH: f32 = 200.;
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
const MINOR_TICK_HEIGHT: f32 = 4.;
const MAJOR_TICK_HEIGHT: f32 = 7.;
/// `getThumbSize`.
const THUMB_WIDTH: f32 = FOCUSED_THUMB_HALF_WIDTH * 2. + 1.;
/// `calculateTickRect`.
const TICK_Y: f32 = FOCUS_BORDER + THUMB_OVERHANG + TICK_TOP;
/// `getBaseline`: the row's label is level with a horizontal track.
pub const BASELINE: i32 = (THUMB_OVERHANG + 2. * FOCUS_BORDER + BORDER) as i32;
/// How long after a press beside the thumb it moves on, and how often it then does.
const REPEAT_DELAY: Duration = Duration::from_millis(400);
const REPEAT_PERIOD: Duration = Duration::from_millis(200);

pub enum SliderEvent {
    /// The value changed, by the user.
    Changed(i32),
}

/// What is written beside the values.
enum Labels {
    None,
    /// The numbers at the large ticks (`JSlider.createStandardLabels`).
    Numbers,
    /// Texts at values of its own (`setLabelTable`).
    Texts(Vec<(i32, SharedString)>),
}

pub struct Slider {
    minimum: i32,
    maximum: i32,
    value: i32,
    vertical: bool,
    inverted: bool,
    length: f32,
    /// The small and the large ticks' distances, 0 for none.
    ticks: (i32, i32),
    /// Only the values at the ticks count (`setSnapToTicks`).
    snaps: bool,
    labels: Labels,
    enabled: bool,
    focus: FocusHandle,
    /// Where the thumb is held, from its left or upper edge, and where that edge is.
    drag: Option<(f32, f32)>,
    /// The value when the thumb was taken.
    dragged_from: i32,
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

/// Where the values are, along the slider (`BasicSliderUI.trackRect`): from where and how far.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Track {
    start: f32,
    length: f32,
    minimum: i32,
    maximum: i32,
    /// The greatest value comes first.
    vertical: bool,
    inverted: bool,
}

impl Track {
    fn range(self) -> f32 {
        (self.maximum - self.minimum).max(1) as f32
    }

    /// `xPositionForValue` and `yPositionForValue`.
    fn position(self, value: i32) -> f32 {
        let steps = if self.vertical != self.inverted { self.maximum - value } else { value - self.minimum };
        let end = self.start + self.length - 1.;
        if self.inverted && !self.vertical {
            // From the track's right, not its left.
            let steps = value - self.minimum;
            return (end - (steps as f32 * self.length / self.range()).round()).max(self.start);
        }
        (self.start + (steps as f32 * self.length / self.range()).round()).min(end)
    }

    /// `valueForXPosition` and `valueForYPosition`.
    fn value(self, at: f32) -> i32 {
        let steps = if at <= self.start {
            0
        } else if at >= self.start + self.length - 1. {
            self.maximum - self.minimum
        } else {
            ((at - self.start) * self.range() / self.length).round() as i32
        };
        if self.vertical != self.inverted { self.maximum - steps } else { self.minimum + steps }
    }
}

/// `getHPath`, and `getVPath`, which is the same with the axes swapped: the thumb with its edge at `along`, on a slider at
/// `origin`.
fn thumb_path(along: f32, vertical: bool, origin: (f32, f32)) -> [Segment; 9] {
    let (x1, y1) = (along + FOCUS_BORDER, FOCUS_BORDER);
    let x2 = x1 + THUMB_WIDTH - FOCUS_BORDER * 2.;
    let x3 = THUMB_HALF_WIDTH + 1. + x1;
    let y2 = y1 + THUMB_OVERHANG;
    let y3 = y1 + THUMB_HEIGHT - FOCUS_BORDER * 2.;
    let at = |x: f32, y: f32| if vertical { (origin.0 + y, origin.1 + x) } else { (origin.0 + x, origin.1 + y) };
    let line = |x: f32, y: f32| {
        let (x, y) = at(x, y);
        Segment::Line(x, y)
    };
    let (x, y) = at(x1 + ARC, y1);
    [
        Segment::Move(x, y),
        line(x2 - ARC, y1),
        line(x2, y1 + ARC),
        line(x2, y2),
        line(x3, y3),
        line(x1, y2),
        line(x1, y1 + ARC),
        line(x1 + ARC, y1),
        Segment::Close,
    ]
}

/// A label, laid out.
struct Label {
    value: i32,
    text: SharedString,
    width: f32,
}

impl Slider {
    /// One from `minimum` to `maximum`, without ticks or labels.
    pub fn new(minimum: i32, maximum: i32, value: i32, cx: &mut Context<Self>) -> Self {
        let maximum = maximum.max(minimum);
        Self {
            minimum,
            maximum,
            value: value.clamp(minimum, maximum),
            vertical: false,
            inverted: false,
            length: LENGTH,
            ticks: (0, 0),
            snaps: false,
            labels: Labels::None,
            enabled: true,
            focus: cx.focus_handle(),
            drag: None,
            dragged_from: 0,
            held: None,
            origin: Point::default(),
        }
    }

    /// One with a tick and a text for each of a few choices, whose values count from 0.
    pub fn of_choices(texts: Vec<SharedString>, chosen: usize, cx: &mut Context<Self>) -> Self {
        let last = texts.len().saturating_sub(1) as i32;
        let texts = texts.into_iter().enumerate().map(|(value, text)| (value as i32, text)).collect();
        Self::new(0, last, chosen as i32, cx).with_ticks(0, 1).with_labels(texts)
    }

    /// With its values the other way round: the least at the right, or at the top (`setInverted`).
    pub fn inverted(mut self) -> Self {
        self.inverted = true;
        self
    }

    /// Stands it up (`SwingConstants.VERTICAL`).
    pub fn vertical(mut self) -> Self {
        self.vertical = true;
        self
    }

    /// Small ticks and large ones, each that far apart; 0 for none (`setMinorTickSpacing`, `setMajorTickSpacing`, `setPaintTicks`).
    pub fn with_ticks(mut self, minor: i32, major: i32) -> Self {
        self.ticks = (minor.max(0), major.max(0));
        self
    }

    /// Moves it from tick to tick, though the thumb follows the mouse while it is dragged (`setSnapToTicks`).
    pub fn snapping(mut self) -> Self {
        self.snaps = true;
        self
    }

    /// Shows the numbers at the large ticks (`setPaintLabels` without labels of its own).
    pub fn with_numbers(mut self) -> Self {
        self.labels = Labels::Numbers;
        self
    }

    /// Shows a text at each of these values (`setLabelTable`).
    pub fn with_labels(mut self, labels: Vec<(i32, SharedString)>) -> Self {
        self.labels = Labels::Texts(labels);
        self
    }

    /// Makes it longer or shorter than the usual 200.
    pub fn with_length(mut self, length: f32) -> Self {
        self.length = length;
        self
    }

    pub fn value(&self) -> i32 {
        self.value
    }

    /// Sets the value without an event.
    pub fn set_value(&mut self, value: i32, cx: &mut Context<Self>) {
        self.value = value.clamp(self.minimum, self.maximum);
        cx.notify();
    }

    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.enabled != enabled {
            self.enabled = enabled;
            cx.notify();
        }
    }

    /// The texts of its own beside the values.
    pub fn texts(&self) -> Vec<SharedString> {
        match &self.labels {
            Labels::Texts(texts) => texts.iter().map(|(_, text)| text.clone()).collect(),
            Labels::None | Labels::Numbers => Vec::new(),
        }
    }

    /// The preferred size: the thumb, the ticks and the labels beside each other, as long as the slider is.
    pub fn size(&self, window: &Window, cx: &App) -> (f32, f32) {
        let labels = self.laid_out_labels(window, cx);
        let label_room = match (labels.is_empty(), self.vertical) {
            (true, _) => 0.,
            (false, true) => labels.iter().map(|label| label.width).fold(0., f32::max),
            (false, false) => self.label_metrics(cx).height as f32,
        };
        let across = THUMB_HEIGHT + self.tick_room() + label_room;
        if self.vertical { (across, self.length) } else { (self.length, across) }
    }

    /// `getTickLength`, if it has any ticks.
    fn tick_room(&self) -> f32 {
        if self.ticks == (0, 0) { 0. } else { MAJOR_TICK_HEIGHT }
    }

    /// The labels' font: the interface's for texts of its own, `Slider.font` for numbers, which is macOS's own small one, as the
    /// IDE doesn't replace it.
    fn label_font(&self, cx: &App) -> (gpui::Font, Pixels) {
        let theme = cx.theme();
        match self.labels {
            Labels::Numbers if cfg!(target_os = "macos") => (gpui::font("Lucida Grande"), px(11.)),
            Labels::Numbers => (crate::fonts::ui_font(&theme.ui_font_family), crate::fonts::small_font_size(theme.ui_font_size)),
            Labels::None | Labels::Texts(_) => (crate::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size),
        }
    }

    fn label_metrics(&self, cx: &App) -> FontMetrics {
        let (font, size) = self.label_font(cx);
        FontMetrics::new(&font.family, size, font.weight, cx)
    }

    fn laid_out_labels(&self, window: &Window, cx: &App) -> Vec<Label> {
        let texts: Vec<(i32, SharedString)> = match &self.labels {
            Labels::Texts(texts) => texts.clone(),
            Labels::Numbers => self.every(self.ticks.1).map(|value| (value, value.to_string().into())).collect(),
            Labels::None => Vec::new(),
        };
        let (font, size) = self.label_font(cx);
        let label = |(value, text): (i32, SharedString)| Label { value, width: java_string_width(&text, &font, size, window).into(), text };
        texts.into_iter().map(label).collect()
    }

    /// The values from the least on, that far apart.
    fn every(&self, distance: i32) -> impl Iterator<Item = i32> + use<> {
        let step = if distance > 0 { distance as usize } else { usize::MAX };
        (self.minimum..=self.maximum).step_by(step).take(if distance > 0 { usize::MAX } else { 0 })
    }

    fn track(&self, window: &Window, cx: &App) -> Track {
        let labels = self.laid_out_labels(window, cx);
        // `calculateTrackBuffer`: half of the wider of the outer labels stays free at both sides.
        let outer = [labels.iter().min_by_key(|label| label.value), labels.iter().max_by_key(|label| label.value)];
        let buffer = match (self.vertical, labels.is_empty()) {
            (_, true) => FOCUSED_THUMB_HALF_WIDTH + 1.,
            (true, false) => (self.label_metrics(cx).height / 2) as f32,
            (false, false) => (outer.into_iter().flatten().map(|label| label.width).fold(0., f32::max) / 2.).trunc(),
        };
        let start = if self.vertical && !labels.is_empty() {
            buffer.max(FOCUSED_THUMB_HALF_WIDTH) + 1.
        } else {
            buffer.max(FOCUSED_THUMB_HALF_WIDTH)
        };
        let (minimum, maximum) = (self.minimum, self.maximum);
        Track { start, length: self.length - 2. * start, minimum, maximum, vertical: self.vertical, inverted: self.inverted }
    }

    /// The thumb's left or upper edge.
    fn thumb(&self, track: Track) -> f32 {
        self.drag.map_or_else(|| track.position(self.value) - FOCUSED_THUMB_HALF_WIDTH, |(_, at)| at)
    }

    /// How far a place in the window is along the slider, and across it.
    fn along(&self, position: Point<Pixels>) -> (f32, f32) {
        let at = position - self.origin;
        let (x, y) = (f32::from(at.x), f32::from(at.y));
        if self.vertical { (y, x) } else { (x, y) }
    }

    /// How far an arrow key moves it (`scrollByUnit`): by one, or to the next tick, of the small ones if there are any.
    fn unit(&self) -> i32 {
        let tick = if self.ticks.0 > 0 { self.ticks.0 } else { self.ticks.1 };
        if self.snaps { tick.max(1) } else { 1 }
    }

    /// How far a press beside the thumb moves it (`scrollByBlock`): by a tenth of the range, at least as far as a key.
    fn block(&self) -> i32 {
        ((self.maximum - self.minimum) / 10).max(self.unit())
    }

    /// The value at the tick closest to `value`; between two, the one it came toward.
    fn snapped(&self, value: i32, before: i32) -> i32 {
        let steps = (value - self.minimum) as f32 / self.unit() as f32;
        let steps = if value < before { (steps - 0.5).ceil() } else { (steps + 0.5).floor() };
        self.minimum + steps as i32 * self.unit()
    }

    fn change(&mut self, value: i32, cx: &mut Context<Self>) {
        let value = value.clamp(self.minimum, self.maximum);
        if self.value != value {
            self.value = value;
            cx.emit(SliderEvent::Changed(value));
        }
        cx.notify();
    }

    /// `scrollDueToClickInTrack`, if the mouse is beside the thumb and there is anywhere to go. Whether it was.
    fn step_to(&mut self, at: f32, track: Track, cx: &mut Context<Self>) -> bool {
        let thumb = self.thumb(track);
        let to_end = if at < thumb {
            false
        } else if at > thumb + THUMB_WIDTH {
            true
        } else {
            return false;
        };
        let up = to_end != (self.vertical != self.inverted);
        if self.value == if up { self.maximum } else { self.minimum } {
            return false;
        }
        let block = if up { self.block() } else { -self.block() };
        self.change(self.value.saturating_add(block), cx);
        true
    }

    fn pressed(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.enabled {
            return;
        }
        window.focus(&self.focus, cx);
        let (at, across) = self.along(event.position);
        let track = self.track(window, cx);
        let thumb = self.thumb(track);
        if (thumb..thumb + THUMB_WIDTH).contains(&at) && across < THUMB_HEIGHT {
            self.drag = Some((at - thumb, thumb));
            self.dragged_from = self.value;
        } else if self.step_to(at, track, cx) {
            let repeat = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(REPEAT_DELAY).await;
                while let Ok(true) =
                    this.update(cx, |this, cx| this.held.as_ref().is_some_and(|held| held.0 == at) && this.step_to(at, track, cx))
                {
                    cx.background_executor().timer(REPEAT_PERIOD).await;
                }
            });
            self.held = Some((at, repeat));
        }
        cx.notify();
    }

    fn dragged(&mut self, event: &MouseMoveEvent, window: &Window, cx: &mut Context<Self>) {
        let Some((offset, _)) = self.drag else { return };
        let track = self.track(window, cx);
        let ends = [self.minimum, self.maximum].map(|value| track.position(value) - FOCUSED_THUMB_HALF_WIDTH);
        let at = (self.along(event.position).0 - offset).clamp(ends[0].min(ends[1]), ends[0].max(ends[1]));
        self.drag = Some((offset, at));
        self.change(track.value(at + FOCUSED_THUMB_HALF_WIDTH), cx);
    }

    fn released(&mut self, cx: &mut Context<Self>) {
        self.held = None;
        if self.drag.take().is_some() {
            self.change(self.snapped(self.value, self.dragged_from), cx);
        }
    }

    fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if !self.enabled || event.keystroke.modifiers.modified() {
            return;
        }
        // `BasicSliderUI.Actions`: the other way round, whichever way the slider lies.
        let (way, first, last) = if self.inverted { (-1, self.maximum, self.minimum) } else { (1, self.minimum, self.maximum) };
        let value = match event.keystroke.key.as_str() {
            "left" | "down" => self.value.saturating_sub(way * self.unit()),
            "right" | "up" => self.value.saturating_add(way * self.unit()),
            "pagedown" => self.value.saturating_sub(way * self.block()),
            "pageup" => self.value.saturating_add(way * self.block()),
            "home" => first,
            "end" => last,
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
        // Everything is laid out along the slider and across it.
        let place = |along: f32, across: f32| if self.vertical { point(px(across), px(along)) } else { point(px(along), px(across)) };
        let area = |along: f32, across: f32, length: f32, width: f32| {
            let end = place(along + length, across + width);
            Bounds::from_corners(origin + place(along, across), origin + end)
        };
        // `paintTrack`, both of the line's ends included.
        window.paint_quad(gpui::fill(
            area(track.start, FOCUS_BORDER + THUMB_OVERHANG - TRACK_THICKNESS, track.length + 1., TRACK_THICKNESS),
            track_color,
        ));
        let clip = area(0., 0., self.length, TICK_Y + MAJOR_TICK_HEIGHT + TICK_BOTTOM);
        let stroke = |color, width, normalize| Paint { fill: None, stroke: Some(Stroke::new(color, width)), normalize };
        // `paintMinorTickForHorizSlider` and the like: the large ones over the small ones.
        for (distance, height) in [(self.ticks.0, MINOR_TICK_HEIGHT), (self.ticks.1, MAJOR_TICK_HEIGHT)] {
            let tick = |value: i32| {
                let along = track.position(value) + 1.;
                let (from, to) = (origin + place(along, TICK_Y), origin + place(along, TICK_Y + height));
                [Segment::Move(from.x.into(), from.y.into()), Segment::Line(to.x.into(), to.y.into())]
            };
            let ticks: Vec<Segment> = self.every(distance).flat_map(tick).collect();
            paint_path(&ticks, stroke(tick_color, BORDER, StrokeControl::Unsmoothed), clip, window, cx);
        }
        // `paintThumb`, which the ring of the focus at the ends goes beyond.
        let path = thumb_path(thumb, self.vertical, (origin.x.into(), origin.y.into()));
        let around = area(thumb - 1., -1., THUMB_WIDTH + 2., THUMB_HEIGHT + 4.);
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
        let metrics = self.label_metrics(cx);
        let (font, text_size) = self.label_font(cx);
        let theme = cx.theme();
        let color = match self.enabled {
            true => theme.color_or("Label.foreground", 0xDFE1E5),
            false => theme.color_or("Label.disabledForeground", 0x8C8C8C),
        };
        // `calculateLabelRect`: past the ticks.
        let beside = TICK_Y + self.tick_room() + TICK_BOTTOM;
        let label = |label: Label| {
            // `paintHorizontalLabel` and `paintVerticalLabel`: centered on the value by whole pixels.
            let at = track.position(label.value);
            let (x, y) = match self.vertical {
                true => (beside, at - (metrics.height / 2) as f32),
                false => (at - (label.width / 2.).trunc(), beside),
            };
            div()
                .absolute()
                .left(px(x))
                .top(metrics.top_for_baseline(y as i32 + metrics.ascent))
                .h(metrics.line_height())
                .line_height(metrics.line_height())
                .font(font.clone())
                .text_size(text_size)
                .text_color(color)
                .whitespace_nowrap()
                .child(label.text)
        };
        let labels: Vec<_> = self.laid_out_labels(window, cx).into_iter().map(label).collect();
        let (width, height) = self.size(window, cx);
        let this = cx.entity();
        div()
            .relative()
            .flex_none()
            .w(px(width))
            .h(px(height))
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
    use gpui::{Modifiers, TestAppContext, VisualTestContext};

    #[test]
    fn values_and_places() {
        // The Diff & Merge page's: "Disable" is 45 wide.
        let track = Track { start: 22., length: 156., minimum: 0, maximum: 4, vertical: false, inverted: false };
        assert_eq!([0, 1, 2, 3, 4].map(|value| track.position(value)), [22., 61., 100., 139., 177.]);
        assert_eq!([0., 41., 42., 125., 300.].map(|x| track.value(x)), [0, 0, 1, 3, 4]);
        // From 0 to 100 without labels, as in the reference.
        let track = Track { start: 11., length: 178., minimum: 0, maximum: 100, vertical: false, inverted: false };
        assert_eq!([5., 11., 100., 187., 188., 195.].map(|x| track.value(x)), [0, 0, 50, 99, 100, 100]);
        let track = Track { vertical: true, ..track };
        assert_eq!([5., 11., 100., 187., 188., 195.].map(|y| track.value(y)), [100, 100, 50, 1, 0, 0]);
        assert_eq!([100, 60, 0].map(|value| track.position(value)), [11., 82., 188.]);
        // The other way round, 10 less where the reference says where the thumb starts.
        let track = Track { inverted: true, ..track };
        assert_eq!([5., 11., 60., 100., 187., 188.].map(|y| track.value(y)), [0, 0, 28, 50, 99, 100]);
        assert_eq!([0, 1, 33, 60, 99, 100].map(|value| track.position(value) - 10.), [1., 3., 60., 108., 177., 178.]);
        let track = Track { vertical: false, ..track };
        assert_eq!([5., 11., 60., 100., 187., 188.].map(|x| track.value(x)), [100, 100, 72, 50, 1, 0]);
        assert_eq!([0, 1, 33, 60, 99, 100].map(|value| track.position(value) - 10.), [178., 176., 119., 71., 2., 1.]);
    }

    /// The reference's own, from 60.
    #[gpui::test]
    fn the_other_way_round(cx: &mut TestAppContext) {
        for vertical in [false, true] {
            cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
            let (slider, mut cx) = cx.add_window_view(|_, cx| {
                let slider = Slider::new(0, 100, 60, cx).inverted();
                if vertical { slider.vertical() } else { slider }
            });
            let cx = &mut cx;
            let at = |along: f32| if vertical { point(px(10.), px(along)) } else { point(px(along), px(10.)) };
            let pressed = [20., 180.].map(|along| {
                slider.update(cx, |slider, cx| slider.set_value(60, cx));
                cx.simulate_click(at(along), Modifiers::default());
                slider.read_with(cx, |slider, _| slider.value())
            });
            assert_eq!(pressed, if vertical { [50, 70] } else { [70, 50] });
            let keyed = ["up", "right", "down", "left", "pageup", "pagedown", "home", "end"].map(|key| {
                slider.update(cx, |slider, cx| slider.set_value(60, cx));
                cx.simulate_keystrokes(key);
                slider.read_with(cx, |slider, _| slider.value())
            });
            assert_eq!(keyed, [59, 59, 61, 61, 50, 70, 100, 0]);
        }
    }

    fn slider(vertical: bool, cx: &mut TestAppContext) -> (gpui::Entity<Slider>, VisualTestContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        cx.add_window_view(|_, cx| {
            let slider = Slider::new(0, 100, 60, cx);
            if vertical { slider.vertical() } else { slider }
        })
    }

    #[gpui::test]
    fn keys_and_presses(cx: &mut TestAppContext) {
        for vertical in [false, true] {
            let (slider, mut cx) = slider(vertical, cx);
            let cx = &mut cx;
            let value = |cx: &mut VisualTestContext| slider.read_with(cx, |slider, _| slider.value());
            let at = |along: f32| if vertical { point(px(10.), px(along)) } else { point(px(along), px(10.)) };
            // Beside the thumb, toward the greater values, which are at the top or at the right.
            cx.simulate_click(at(if vertical { 20. } else { 180. }), Modifiers::default());
            assert_eq!(value(cx), 70, "a tenth of the range");
            cx.simulate_keystrokes("down left");
            assert_eq!(value(cx), 68, "the press focused it");
            cx.simulate_keystrokes("up pageup");
            assert_eq!(value(cx), 79);
            cx.simulate_keystrokes("home");
            assert_eq!(value(cx), 0);
            // The thumb, held by its middle and dragged beyond the greatest value.
            let (from, to) = if vertical { (188., -50.) } else { (11., 250.) };
            cx.simulate_mouse_down(at(from), MouseButton::Left, Modifiers::default());
            cx.simulate_mouse_move(at(100.), MouseButton::Left, Modifiers::default());
            assert_eq!(value(cx), 50);
            cx.simulate_mouse_move(at(to), MouseButton::Left, Modifiers::default());
            cx.simulate_mouse_up(at(to), MouseButton::Left, Modifiers::default());
            assert_eq!(value(cx), 100);
        }
    }

    #[gpui::test]
    fn one_that_snaps_goes_from_tick_to_tick(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (slider, mut cx) = cx.add_window_view(|_, cx| Slider::new(0, 100, 50, cx).with_ticks(0, 25).snapping());
        let cx = &mut cx;
        let value = |cx: &mut VisualTestContext| slider.read_with(cx, |slider, _| slider.value());
        cx.simulate_mouse_down(point(px(100.), px(10.)), MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(point(px(140.), px(10.)), MouseButton::Left, Modifiers::default());
        assert_eq!(value(cx), 72, "the thumb follows the mouse");
        cx.simulate_mouse_up(point(px(140.), px(10.)), MouseButton::Left, Modifiers::default());
        assert_eq!(value(cx), 75);
        cx.simulate_keystrokes("right");
        assert_eq!(value(cx), 100);
        cx.simulate_keystrokes("pagedown left");
        assert_eq!(value(cx), 50);
        slider.read_with(cx, |slider, _| {
            // A small step of 25 has no middle in whole numbers, one of 50 has.
            assert_eq!([12, 13].map(|value| slider.snapped(value, 0)), [0, 25]);
        });
    }

    #[gpui::test]
    fn a_disabled_one_stays_as_it_is(cx: &mut TestAppContext) {
        let (slider, mut cx) = slider(false, cx);
        let cx = &mut cx;
        slider.update(cx, |slider, cx| slider.set_enabled(false, cx));
        cx.simulate_click(point(px(180.), px(10.)), Modifiers::default());
        cx.simulate_keystrokes("home");
        assert_eq!(slider.read_with(cx, |slider, _| slider.value()), 60);
    }
}
