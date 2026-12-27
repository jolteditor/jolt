// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/color-picker/src/com/intellij/ui/colorpicker/ColorPickerPopupProviderImpl.java
// - platform/platform-impl/color-picker/src/com/intellij/ui/colorpicker/ColorPickerModel.kt
// - platform/platform-impl/color-picker/src/com/intellij/ui/colorpicker/LightCalloutPopup.kt
// - platform/platform-impl/color-picker/src/com/intellij/ui/colorpicker/SaturationBrightnessComponent.kt
// - platform/platform-impl/color-picker/src/com/intellij/ui/colorpicker/ColorAdjustPanel.kt
// - platform/platform-impl/color-picker/src/com/intellij/ui/colorpicker/ColorValuePanel.kt
// - platform/platform-impl/color-picker/src/com/intellij/ui/colorpicker/RecentColorsPalette.kt
// - platform/platform-impl/src/com/intellij/ui/ColorPicker.java (recent colors)

//! A picker of a color (`ColorPickerPopupProviderImpl`), in a balloon of the window: a square of saturations and brightnesses, a
//! slider for the hue and one for the opacity, fields for the values, and the colors picked before. Each change counts at once.

mod layout;
mod paint;

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, Bounds, Context, DispatchPhase, Entity, EventEmitter, FocusHandle, Focusable as _, Global,
    InteractiveElement as _, IntoElement, Keystroke, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels,
    Point, Render, RenderImage, ScrollEvent, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window,
    canvas, div, point, px,
};
use jolt_theme::Color;

use crate::balloon::{self, BalloonStyle, Position};
use crate::color_util::{hsb_to_rgb, rgb_to_hsb};
use crate::form::{self, BorderedField};
use crate::pipette::{self, Look, Pipette, PipetteEvent};
use crate::popup_menu::ActionTexts;
use crate::text_field::{Filtered, HorizontalAlignment, TextField, TextFieldEvent, TextFilter};
use crate::wheel::Wheel;
use crate::{ActiveTheme as _, FontMetrics, Theme, hsla};

use layout::{Place, Places, RECENT_COLUMNS, RECENT_ROWS, Sizes};

const BUNDLE: &str = "messages.IdeBundle";
/// `ide.tooltip.animationCycle`.
const ANIMATION_CYCLE: Duration = Duration::from_millis(150);
/// `TEXT_FIELDS_UPDATING_DELAY`.
const UPDATE_DELAY: Duration = Duration::from_millis(300);
/// How long a color that the pipette is over waits before it counts (`ColorPickerPopupProviderImpl.showPopup`).
const PIPETTE_DELAY: Duration = Duration::from_millis(150);
/// `PICKER_TEXT_COLOR`.
const TEXT_COLOR: u32 = 0xBABABA;
/// The characters a field takes (`fieldLength`).
const DIGITS: usize = 3;
const HEX_DIGITS: usize = 6;
const HEX_DIGITS_WITH_OPACITY: usize = 8;
/// `BalloonImpl.ARC`'s default (`ToolTip.arc`).
const ARC: i32 = 4;

/// What pickers keep: the colors picked last, and how they show a color's values.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ColorPickerSettings {
    pub recent: Vec<Color>,
    /// The hue, saturation and brightness in place of red, green and blue (`ColorFormat`).
    pub hsb: bool,
    /// The opacity up to 255 rather than in percent (`AlphaFormat`).
    pub opacity_in_bytes: bool,
    /// The same as `hsb` for the dialog that chooses a color (`crate::color_chooser`).
    pub chooser_hsb: bool,
}

impl Global for ColorPickerSettings {}

impl ColorPickerSettings {
    /// `ColorPicker.saveRecentColor`, which leaves the list as it was once it is full.
    fn remember(&mut self, color: Color) {
        let mut recent = self.recent.clone();
        if let Some(index) = recent.iter().position(|other| *other == color) {
            recent.remove(index);
        }
        recent.insert(0, color);
        if recent.len() <= (RECENT_ROWS * RECENT_COLUMNS) as usize {
            self.recent = recent;
        }
    }
}

pub enum ColorPickerEvent {
    /// The user picks this color, and may go on to another.
    Changed(Color),
    /// It is gone.
    Closed,
}

/// The parts that follow the mouse.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Part {
    Square,
    Hue,
    Opacity,
}

/// The fields, in their order.
const OPACITY: usize = 3;
const HEX: usize = 4;

/// What takes the focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stop {
    Slider(Part),
    /// The labels above the first three fields, which switch what these show, and the one above the opacity's.
    Format,
    OpacityFormat,
    Field(usize),
    Recent(usize),
}

/// What a key does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KeyAction {
    Close { keep: bool },
    Focus { back: bool },
    Slide(Part, i32),
    Increase(usize, i32),
    Pick(usize),
}

/// How a button looks (`ButtonPanel.Status`, `ColorButton.Status`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Status {
    #[default]
    Normal,
    Hover,
    Pressed,
}

/// What an image is painted for.
type ImageKey = (i32, i32, [u8; 4], u32);

pub struct ColorPicker {
    /// The point of the window it points at.
    point: Point<Pixels>,
    /// What gets the focus back.
    owner: FocusHandle,
    /// `ColorPickerModel`.
    color: Color,
    changed: bool,
    with_opacity: bool,
    /// The sliders' values, a hue in degrees and an opacity.
    hue: i32,
    opacity: i32,
    fields: [Entity<TextField>; 5],
    hsb: bool,
    opacity_in_bytes: bool,
    /// The colors as they were when it opened.
    recent: Vec<Color>,
    stops: Vec<(Stop, FocusHandle)>,
    /// How the buttons look that aren't as usual.
    statuses: Vec<(Stop, Status)>,
    dragging: Option<Part>,
    wheel: Wheel,
    /// A field that was typed into, whose value counts in a moment (`updateAlarm`).
    typed: Option<(usize, Task<()>)>,
    /// The pipette while it picks a color from the screen.
    pipette: Option<(Entity<Pipette>, Subscription)>,
    /// The color that the pipette is over, until it counts.
    coming: Option<Task<()>>,
    images: HashMap<Part, (ImageKey, Arc<RenderImage>)>,
    /// How far the balloon has faded in, and what fades it.
    shown: f32,
    closing: bool,
    fade: Option<Task<bool>>,
    viewport: gpui::Size<Pixels>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ColorPickerEvent> for ColorPicker {}

/// `DigitColorDocument`.
fn digits_filter(most: u32) -> TextFilter {
    Rc::new(move |rest, at, typed| {
        if rest.chars().count() + typed.chars().count() > DIGITS {
            return Filtered::Nothing;
        }
        let digits: String = typed.chars().filter(char::is_ascii_digit).collect();
        let whole: String = rest.chars().take(at).chain(digits.chars()).chain(rest.chars().skip(at)).collect();
        if whole.parse::<u32>().is_ok_and(|value| value <= most) { Filtered::Insert(digits) } else { Filtered::Nothing }
    })
}

/// `HexColorDocument`: a whole color replaces the one there.
fn hex_filter(length: usize) -> TextFilter {
    Rc::new(move |rest, _, typed| {
        if Color::from_hex(typed).is_some() {
            return Filtered::Everything(typed.trim_start_matches('#').to_uppercase());
        }
        if rest.chars().count() + typed.chars().count() > length {
            return Filtered::Nothing;
        }
        Filtered::Insert(typed.chars().filter(char::is_ascii_hexdigit).collect::<String>().to_uppercase())
    })
}

/// `Math.round`.
fn round(value: f32) -> i32 {
    (value + 0.5).floor() as i32
}

/// `convertHexToColor`.
fn hex_color(text: &str) -> Color {
    let value = u32::from_str_radix(text, 16).unwrap_or(0);
    if text.len() > HEX_DIGITS {
        let [r, g, b, a] = value.to_be_bytes();
        Color::rgba(r, g, b, a)
    } else {
        Color::from_rgb(value)
    }
}

impl ColorPicker {
    /// Shows a picker of `color` that points at `point` (in the window), and has the focus until it gives it back to `owner`.
    pub fn open(
        color: Option<Color>,
        with_opacity: bool,
        point: Point<Pixels>,
        owner: FocusHandle,
        window: &mut Window,
        cx: &mut gpui::App,
    ) -> Entity<Self> {
        let picker = cx.new(|cx| Self::new(color.unwrap_or(Color::WHITE), with_opacity, point, owner, window, cx));
        // `withFocus`: the field with the hexadecimal digits.
        let focus = picker.read(cx).fields[HEX].focus_handle(cx);
        window.focus(&focus, cx);
        picker
    }

    fn new(
        color: Color,
        with_opacity: bool,
        point: Point<Pixels>,
        owner: FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let settings = cx.try_global::<ColorPickerSettings>().cloned().unwrap_or_default();
        let fields: [Entity<TextField>; 5] = std::array::from_fn(|_| {
            cx.new(|cx| {
                let mut field = TextField::new(cx);
                field.set_alignment(HorizontalAlignment::Center);
                field
            })
        });
        let mut subscriptions = Vec::new();
        for (index, field) in fields.iter().enumerate() {
            subscriptions.push(cx.subscribe_in(field, window, move |this, field, _: &TextFieldEvent, window, cx| {
                if field.read(cx).was_edited() {
                    this.update_later(index, window, cx);
                }
            }));
            // `ColorValueField`: its text is selected while it has the focus.
            let focus = field.focus_handle(cx);
            let (gained, lost) = (field.clone(), field.clone());
            subscriptions.push(cx.on_focus(&focus, window, move |_, _, cx| gained.update(cx, |field, cx| field.select_all(cx))));
            subscriptions.push(cx.on_blur(&focus, window, move |_, _, cx| lost.update(cx, |field, cx| field.move_to_end(cx))));
        }
        // `LayoutFocusTraversalPolicy`: by their places.
        let mut stops = vec![(Stop::Slider(Part::Hue), cx.focus_handle())];
        if with_opacity {
            stops.push((Stop::Slider(Part::Opacity), cx.focus_handle()));
        }
        stops.push((Stop::Format, cx.focus_handle()));
        if with_opacity {
            stops.push((Stop::OpacityFormat, cx.focus_handle()));
        }
        for index in 0..fields.len() {
            if index != OPACITY || with_opacity {
                stops.push((Stop::Field(index), fields[index].focus_handle(cx)));
            }
        }
        if !settings.recent.is_empty() {
            stops.extend((0..(RECENT_ROWS * RECENT_COLUMNS) as usize).map(|index| (Stop::Recent(index), cx.focus_handle())));
        }
        for (stop, focus) in &stops {
            let stop = *stop;
            if matches!(stop, Stop::Format | Stop::OpacityFormat) {
                subscriptions.push(cx.on_focus(focus, window, move |this, _, cx| this.set_status(stop, Status::Hover, cx)));
                subscriptions.push(cx.on_blur(focus, window, move |this, _, cx| this.set_status(stop, Status::Normal, cx)));
            } else if !matches!(stop, Stop::Field(_)) {
                subscriptions.push(cx.on_focus(focus, window, |_, _, cx| cx.notify()));
                subscriptions.push(cx.on_blur(focus, window, |_, _, cx| cx.notify()));
            }
        }
        // Its keys come before those of the dialog around it.
        let (this, handle) = (cx.weak_entity(), window.window_handle());
        subscriptions.push(cx.intercept_keystrokes(move |event, window, cx| {
            let Some(picker) = this.upgrade().filter(|_| window.window_handle() == handle) else { return };
            let Some(action) = picker.read(cx).key_action(&event.keystroke, window) else { return };
            cx.stop_propagation();
            window.defer(cx, move |window, cx| picker.update(cx, |picker, cx| picker.press_key(action, window, cx)));
        }));
        let mut this = Self {
            point,
            owner,
            color,
            changed: false,
            with_opacity,
            hue: 0,
            opacity: 0,
            fields,
            hsb: settings.hsb,
            opacity_in_bytes: settings.opacity_in_bytes,
            recent: settings.recent,
            stops,
            statuses: Vec::new(),
            dragging: None,
            wheel: Wheel::default(),
            typed: None,
            pipette: None,
            coming: None,
            images: HashMap::new(),
            shown: 0.,
            closing: false,
            fade: None,
            viewport: window.viewport_size(),
            _subscriptions: subscriptions,
        };
        this.show_values(false, window, cx);
        this.set_filters(cx);
        this.fade = Some(balloon::fade(ANIMATION_CYCLE, cx, |this: &mut Self, progress, cx| {
            this.shown = progress;
            cx.notify();
            !this.closing
        }));
        this
    }

    fn set_filters(&mut self, cx: &mut Context<Self>) {
        let ranges = if self.hsb { [360, 100, 100] } else { [255; 3] };
        for (field, most) in self.fields.iter().zip(ranges) {
            field.update(cx, |field, _| field.set_filter(digits_filter(most)));
        }
        let most = if self.opacity_in_bytes { 255 } else { 100 };
        self.fields[OPACITY].update(cx, |field, _| field.set_filter(digits_filter(most)));
        let length = if self.with_opacity { HEX_DIGITS_WITH_OPACITY } else { HEX_DIGITS };
        self.fields[HEX].update(cx, |field, _| field.set_filter(hex_filter(length)));
    }

    /// The values as the fields show them (`updateTextField`).
    fn values(&self) -> [String; 5] {
        let color = self.color;
        let [first, second, third] = if self.hsb {
            let [hue, saturation, brightness] = rgb_to_hsb(color);
            [round(hue * 360.), round(saturation * 100.), round(brightness * 100.)]
        } else {
            [color.r, color.g, color.b].map(i32::from)
        };
        let opacity = if self.opacity_in_bytes { i32::from(color.a) } else { round(f32::from(color.a) * 100. / 255.) };
        [first.to_string(), second.to_string(), third.to_string(), opacity.to_string(), color.to_hex(self.with_opacity)]
    }

    /// Shows the color in the sliders and in the fields, but for the one with the focus where the color was `typed`
    /// (`colorChanged`).
    fn show_values(&mut self, typed: bool, window: &Window, cx: &mut Context<Self>) {
        let hue = round(rgb_to_hsb(self.color)[0] * 360.);
        // Both ends are red.
        if (self.hue - hue).abs() != 360 {
            self.hue = hue;
        }
        self.opacity = i32::from(self.color.a);
        for (field, value) in self.fields.iter().zip(self.values()) {
            let field = field.clone();
            if field.read(cx).text() != value && !(typed && field.read(cx).is_focused(window)) {
                field.update(cx, |field, cx| {
                    field.set_text(&value, cx);
                    field.move_to_end(cx);
                });
            }
        }
        self.typed = None;
    }

    fn pick(&mut self, color: Color, typed: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.show(color, typed, window, cx);
        self.coming = None;
        cx.emit(ColorPickerEvent::Changed(color));
    }

    /// `ColorPickerModel.setColor`.
    fn show(&mut self, color: Color, typed: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.color = color;
        self.changed = true;
        self.show_values(typed, window, cx);
        cx.notify();
    }

    /// Picks a color from the screen (`ColorPipetteButton`), or gives the one before back.
    fn pick_from_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let before = self.color;
        let pipette = Pipette::pick(Look::Framed, window, cx);
        let events = cx.subscribe_in(&pipette, window, move |this, _, event: &PipetteEvent, window, cx| {
            let color = match *event {
                PipetteEvent::Updated(color) => {
                    this.show(color, false, window, cx);
                    this.coming = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(PIPETTE_DELAY).await;
                        this.update(cx, |_, cx| cx.emit(ColorPickerEvent::Changed(color))).ok();
                    }));
                    return;
                }
                PipetteEvent::Picked(color) => color,
                PipetteEvent::Cancelled => before,
            };
            this.pipette = None;
            this.pick(color, false, window, cx);
        });
        self.pipette = Some((pipette, events));
    }

    fn update_later(&mut self, field: usize, window: &mut Window, cx: &mut Context<Self>) {
        let update = cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(UPDATE_DELAY).await;
            this.update_in(cx, |this, window, cx| this.take_typed(window, cx)).ok();
        });
        self.typed = Some((field, update));
    }

    /// The color typed (`updateColorToColorModel`).
    fn take_typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((field, task)) = self.typed.take() else { return };
        // It may be this very task that runs.
        task.detach();
        let number = |index: usize| self.fields[index].read(cx).text().parse::<u32>().unwrap_or(0);
        let color = if field == HEX {
            hex_color(self.fields[HEX].read(cx).text())
        } else {
            let color = if self.hsb {
                hsb_to_rgb(number(0) as f32 / 360., number(1) as f32 / 100., number(2) as f32 / 100.)
            } else {
                let channel = |index| number(index).min(255) as u8;
                Color::rgb(channel(0), channel(1), channel(2))
            };
            let opacity = if self.opacity_in_bytes { number(OPACITY) as i32 } else { round(number(OPACITY) as f32 * 255. / 100.) };
            Color { a: if self.with_opacity { opacity.clamp(0, 255) as u8 } else { 255 }, ..color }
        };
        self.pick(color, true, window, cx);
    }

    /// `ColorValueField.increaseValue`.
    fn increase(&mut self, field: usize, by: i32, window: &mut Window, cx: &mut Context<Self>) {
        let most = match field {
            0 if self.hsb => 360,
            1 | 2 if self.hsb => 100,
            OPACITY if !self.opacity_in_bytes => 100,
            _ => 255,
        };
        let Ok(value) = self.fields[field].read(cx).text().parse::<i32>() else { return };
        let text = (value + by).clamp(0, most).to_string();
        self.fields[field].update(cx, |field, cx| {
            field.set_text(&text, cx);
            field.move_to_end(cx);
        });
        self.update_later(field, window, cx);
    }

    /// Takes a hue or an opacity from a slider.
    fn slide_to(&mut self, part: Part, value: i32, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        if part == Part::Opacity {
            if std::mem::replace(&mut self.opacity, value) != value {
                self.pick(Color { a: value as u8, ..self.color }, false, window, cx);
            }
            return;
        }
        let gray = self.color.r == self.color.g && self.color.g == self.color.b;
        if std::mem::replace(&mut self.hue, value) != value && !gray {
            let [_, saturation, brightness] = rgb_to_hsb(self.color);
            let color = hsb_to_rgb(value as f32 / 360., saturation, brightness);
            self.pick(Color { a: self.color.a, ..color }, false, window, cx);
        }
    }

    fn slide(&mut self, part: Part, by: i32, window: &mut Window, cx: &mut Context<Self>) {
        let (value, most) = if part == Part::Opacity { (self.opacity, 255) } else { (self.hue, 360) };
        self.slide_to(part, (value + by).clamp(0, most), window, cx);
    }

    /// The mouse pressed or dragged at `position` for a part that starts at `origin` of the window.
    fn follow(
        &mut self,
        part: Part,
        place: Place,
        origin: Point<Pixels>,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let at = position - origin;
        let (x, y) = (f32::from(at.x).floor() as i32, f32::from(at.y).floor() as i32);
        match part {
            Part::Square => {
                let color = self.color_at(place, x, y);
                self.pick(color, false, window, cx);
            }
            Part::Hue | Part::Opacity => {
                let width = paint::slider_width(place);
                let knob = (x - paint::SLIDER_PADDING).clamp(0, width);
                let most = if part == Part::Hue { 360. } else { 255. };
                self.slide_to(part, if width > 0 { round(most * knob as f32 / width as f32) } else { 0 }, window, cx);
            }
        }
    }

    /// `SaturationBrightnessComponent.getColorByPoint`.
    fn color_at(&self, place: Place, x: i32, y: i32) -> Color {
        let (x, y) = (x.clamp(0, place.width), y.clamp(0, place.height));
        let color = hsb_to_rgb(rgb_to_hsb(self.color)[0], x as f32 / place.width as f32, 1. - y as f32 / place.height as f32);
        Color { a: self.color.a, ..color }
    }

    fn focused(&self, window: &Window) -> Option<usize> {
        self.stops.iter().position(|(_, focus)| focus.is_focused(window))
    }

    fn key_action(&self, key: &Keystroke, window: &Window) -> Option<KeyAction> {
        let stop = self.focused(window).filter(|_| !self.closing)?;
        let shift = key.modifiers.shift;
        if key.modifiers.control || key.modifiers.alt || key.modifiers.platform {
            return None;
        }
        let step = if shift { 10 } else { 1 };
        match (key.key.as_str(), self.stops[stop].0) {
            ("escape", _) if !shift => Some(KeyAction::Close { keep: false }),
            ("enter", _) if !shift => Some(KeyAction::Close { keep: true }),
            ("tab", _) => Some(KeyAction::Focus { back: shift }),
            ("left", Stop::Slider(part)) => Some(KeyAction::Slide(part, -step)),
            ("right", Stop::Slider(part)) => Some(KeyAction::Slide(part, step)),
            ("up", Stop::Field(field)) if field != HEX => Some(KeyAction::Increase(field, step)),
            ("down", Stop::Field(field)) if field != HEX => Some(KeyAction::Increase(field, -step)),
            ("space", Stop::Recent(index)) => Some(KeyAction::Pick(index)),
            _ => None,
        }
    }

    fn press_key(&mut self, action: KeyAction, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            KeyAction::Close { keep } => self.close(keep, window, cx),
            KeyAction::Focus { back } => {
                let count = self.stops.len();
                if let Some(index) = self.focused(window) {
                    let next = (index + if back { count - 1 } else { 1 }) % count;
                    window.focus(&self.stops[next].1.clone(), cx);
                }
            }
            KeyAction::Slide(part, by) => self.slide(part, by, window, cx),
            KeyAction::Increase(field, by) => self.increase(field, by, window, cx),
            KeyAction::Pick(index) => self.pick_recent(index, window, cx),
        }
    }

    fn recent_color(&self, index: usize) -> Color {
        self.recent.get(index).copied().unwrap_or(Color::WHITE)
    }

    fn pick_recent(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.pick(self.recent_color(index), false, window, cx);
    }

    /// Switches what the fields show (`ButtonPanel.clicked`).
    fn switch_format(&mut self, stop: Stop, window: &mut Window, cx: &mut Context<Self>) {
        if stop == Stop::Format {
            self.hsb = !self.hsb;
        } else {
            self.opacity_in_bytes = !self.opacity_in_bytes;
        }
        self.show_values(false, window, cx);
        self.set_filters(cx);
        let settings = cx.default_global::<ColorPickerSettings>();
        (settings.hsb, settings.opacity_in_bytes) = (self.hsb, self.opacity_in_bytes);
        cx.notify();
    }

    fn status(&self, stop: Stop) -> Status {
        self.statuses.iter().find(|(other, _)| *other == stop).map(|(_, status)| *status).unwrap_or_default()
    }

    fn set_status(&mut self, stop: Stop, status: Status, cx: &mut Context<Self>) {
        self.statuses.retain(|(other, _)| *other != stop);
        if status != Status::Normal {
            self.statuses.push((stop, status));
        }
        cx.notify();
    }

    /// Fades it out. A color that was picked goes to the recent ones with `keep`; it stays picked without as well.
    pub fn close(&mut self, keep: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        self.take_typed(window, cx);
        self.pipette = None;
        self.closing = true;
        if keep && self.changed {
            let (color, recent) = (self.color, self.recent.clone());
            let settings = cx.default_global::<ColorPickerSettings>();
            settings.recent = recent;
            settings.remember(color);
        }
        if self.focused(window).is_some() {
            window.focus(&self.owner, cx);
        }
        let from = self.shown;
        self.fade = Some(balloon::fade(ANIMATION_CYCLE, cx, move |this: &mut Self, progress, cx| {
            this.shown = (1. - progress).min(from);
            if progress >= 1. {
                for (_, (_, image)) in this.images.drain() {
                    cx.drop_image(image, None);
                }
                cx.emit(ColorPickerEvent::Closed);
            }
            cx.notify();
            true
        }));
        cx.notify();
    }

    fn style(theme: &Theme) -> BalloonStyle {
        BalloonStyle {
            fill: hsla(paint::background(theme)),
            border: theme.color_or("Borders.color", 0x393B40),
            arc: theme.int("ToolTip.arc", ARC) as f32,
            insets: (1., 1., 1., 1.),
            callout_shift: 0.,
            position_change_shift: 2.,
            ..BalloonStyle::tooltip(theme)
        }
    }

    fn places(&self, window: &Window, cx: &gpui::App) -> Places {
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let m = f32::from(crate::text_metrics::java_string_width("m", &font, theme.ui_font_size, window)) as i32;
        let field = |columns: usize| columns as i32 * m + 2 * form::FIELD_INSETS as i32;
        let least = theme.size("TextField.minimumSize", crate::Size::new(49, 24)).width;
        Places::new(&Sizes {
            field: field(DIGITS),
            hex: field(if self.with_opacity { HEX_DIGITS_WITH_OPACITY } else { HEX_DIGITS }),
            least_field: f32::from(least) as i32,
            field_height: form::field_height(cx) as i32,
            label_height: metrics.height,
            button: crate::button::height(cx) as i32 - 2 * form::FIELD_INSETS as i32,
            opacity: self.with_opacity,
            recent: !self.recent.is_empty(),
        })
    }

    /// The image of a part, painted anew once it is for something else.
    fn image(&mut self, part: Part, place: Place, window: &mut Window, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        let scale = window.scale_factor();
        let of = match part {
            Part::Square => rgb_to_hsb(self.color)[0].to_be_bytes(),
            Part::Hue => [0; 4],
            Part::Opacity => [self.color.r, self.color.g, self.color.b, 0],
        };
        let key = (place.width, place.height, of, scale.to_bits());
        if let Some((_, image)) = self.images.get(&part).filter(|(other, _)| *other == key) {
            return Some(image.clone());
        }
        let image = match part {
            Part::Square => paint::square(place, f32::from_be_bytes(of), scale),
            Part::Hue => paint::hues(place, scale),
            Part::Opacity => paint::opacities(place, self.color, scale),
        }?;
        if let Some((_, old)) = self.images.insert(part, (key, image.clone())) {
            cx.drop_image(old, Some(window));
        }
        Some(image)
    }

    /// A part that is pressed and dragged on.
    fn follower(&mut self, part: Part, place: Place, origin: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let image = self.image(part, place, window, cx);
        let theme = cx.theme();
        let focused =
            self.stops.iter().any(|(stop, focus)| *stop == Stop::Slider(part) && focus.is_focused(window)) && window.is_window_active();
        let fill = focused.then(|| paint::focused_fill(theme));
        let knob_border = paint::knob_border(theme);
        let hsb = rgb_to_hsb(self.color);
        let value = if part == Part::Opacity { self.opacity as f32 / 255. } else { self.hue as f32 / 360. };
        let origin = origin + point(px(place.x as f32), px(place.y as f32));
        let focus = self.stops.iter().find(|(stop, _)| *stop == Stop::Slider(part)).map(|(_, focus)| focus.clone());
        at(place)
            .when_some(focus, |element, focus| element.track_focus(&focus))
            // `SliderComponent` doesn't take the focus from a press.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    window.prevent_default();
                    this.dragging = Some(part);
                    this.follow(part, place, origin, event.position, window, cx);
                }),
            )
            .when(part != Part::Square, |element| {
                element.on_scroll(cx.listener(move |this, event: &ScrollEvent, window, cx| {
                    let turned = this.wheel.turn(&event.delta);
                    this.slide(part, -turned, window, cx);
                    cx.stop_propagation();
                }))
            })
            .child(filling(move |bounds, window, cx| match part {
                Part::Square => paint::paint_square(bounds, image, hsb, window, cx),
                _ => paint::paint_slider(bounds, image, value, fill, knob_border, window, cx),
            }))
            .into_any_element()
    }

    fn label(&self, text: SharedString, place: Place, window: &Window, cx: &gpui::App) -> gpui::Div {
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let width = f32::from(crate::text_metrics::java_string_width(&text, &font, theme.ui_font_size, window)) as i32;
        let x = (place.width - width) / 2;
        let baseline = metrics.label_baseline(0, place.height);
        at(place).child(form::text_at(text, x as f32, baseline, theme.ui_font_size, gpui::rgb(TEXT_COLOR).into(), cx))
    }

    /// The labels that switch what the fields under them show.
    fn format_button(&self, stop: Stop, keys: &[&str], place: Place, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let status = self.status(stop);
        let focus = self.stops.iter().find(|(other, _)| *other == stop).map(|(_, focus)| focus.clone());
        let width = place.width / keys.len() as i32;
        let labels: Vec<_> = keys
            .iter()
            .enumerate()
            .map(|(index, key)| {
                let text = ActionTexts::message(BUNDLE, key, &[], cx).unwrap_or_default();
                self.label(text, Place { x: index as i32 * width, y: 0, width, height: place.height }, window, cx)
            })
            .collect();
        at(place)
            .id(if stop == Stop::Format { "color-format" } else { "opacity-format" })
            .when_some(focus, |element, focus| element.track_focus(&focus))
            .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                if this.focused(window).is_none_or(|index| this.stops[index].0 != stop) {
                    this.set_status(stop, if *hovered { Status::Hover } else { Status::Normal }, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                    // `JPanel` doesn't take the focus from a press.
                    window.prevent_default();
                    this.set_status(stop, Status::Pressed, cx);
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseUpEvent, window, cx| {
                    if this.status(stop) == Status::Pressed {
                        this.set_status(stop, Status::Hover, cx);
                        this.switch_format(stop, window, cx);
                    }
                }),
            )
            .child(filling(move |bounds, window, cx| paint::paint_format_border(bounds, status, window, cx)))
            .children(labels)
            .into_any_element()
    }

    fn recent_button(&self, index: usize, place: Place, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let stop = Stop::Recent(index);
        let (color, status) = (self.recent_color(index), self.status(stop));
        let focus = self.stops.iter().find(|(other, _)| *other == stop).map(|(_, focus)| focus.clone());
        let focused = focus.as_ref().is_some_and(|focus| focus.is_focused(window)) && window.is_window_active();
        let look = paint::RecentLook::new(status, focused, cx.theme());
        at(place)
            .id(("recent-color", index))
            .when_some(focus, |element, focus| element.track_focus(&focus))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                this.set_status(stop, if *hovered { Status::Hover } else { Status::Normal }, cx)
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, _, cx| this.set_status(stop, Status::Pressed, cx)),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseUpEvent, window, cx| {
                    if this.status(stop) == Status::Pressed {
                        this.set_status(stop, Status::Hover, cx);
                        this.pick_recent(index, window, cx);
                    }
                }),
            )
            .child(filling(move |bounds, window, cx| paint::paint_recent(bounds, color, look, window, cx)))
            .into_any_element()
    }

    fn field(&self, index: usize, place: Place, cx: &mut Context<Self>) -> AnyElement {
        at(place)
            .when(index != HEX, |element| {
                element.on_scroll(cx.listener(move |this, event: &ScrollEvent, window, cx| {
                    let turned = this.wheel.turn(&event.delta);
                    if turned != 0 {
                        this.increase(index, -turned, window, cx);
                    }
                    cx.stop_propagation();
                }))
            })
            .child(BorderedField::new(self.fields[index].clone(), place.width as f32))
            .into_any_element()
    }
}

fn at(place: Place) -> gpui::Div {
    div().absolute().left(px(place.x as f32)).top(px(place.y as f32)).w(px(place.width as f32)).h(px(place.height as f32))
}

/// Paints all over the element it is in.
fn filling(paint: impl FnOnce(Bounds<Pixels>, &mut Window, &mut gpui::App) + 'static) -> impl IntoElement {
    canvas(|_, _, _| {}, move |bounds, _, window, cx| paint(bounds, window, cx)).absolute().top_0().left_0().size_full()
}

impl Render for ColorPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if window.viewport_size() != self.viewport && !self.closing {
            // `setHideOnFrameResize`.
            cx.defer_in(window, |this, window, cx| this.close(true, window, cx));
        }
        let places = self.places(window, cx);
        let mut style = Self::style(cx.theme());
        let content = (places.width as f32, places.height as f32);
        let pane = balloon::Pane::of(window, cx);
        let placement = balloon::place(&style, content, (f32::from(self.point.x), f32::from(self.point.y)), Position::Below, pane);
        let (left, top) = placement.content_origin(&style);
        // `getPointerColor`: the square's color where the pointer is.
        let tip = ((placement.target.0 - left) as i32, (placement.target.1 - top) as i32);
        style.pointer_fill = (tip.1 < places.square.height).then(|| hsla(Color { a: 255, ..self.color_at(places.square, tip.0, tip.1) }));
        let origin = point(px(left), px(top));

        let mut parts =
            vec![self.follower(Part::Square, places.square, origin, window, cx), self.follower(Part::Hue, places.hue, origin, window, cx)];
        if let Some(place) = places.opacity {
            parts.push(self.follower(Part::Opacity, place, origin, window, cx));
        }
        let color = self.color;
        let ring = paint::ring(cx.theme());
        parts.push(
            at(places.indicator)
                .child(filling(move |bounds, window, cx| paint::paint_indicator(bounds, color, ring, window, cx)))
                .into_any_element(),
        );
        // `ColorPipetteButton`.
        let pipette = pipette::button("pipette", window, cx).size_full();
        parts.push(
            at(places.pipette)
                .child(pipette.on_click(cx.listener(|this, _, window, cx| this.pick_from_screen(window, cx))))
                .into_any_element(),
        );
        let keys: &[&str] = if self.hsb {
            &["colorpanel.label.hue", "colorpanel.label.saturation", "colorpanel.label.brightness"]
        } else {
            &["colorpanel.label.red", "colorpanel.label.green", "colorpanel.label.blue"]
        };
        parts.push(self.format_button(Stop::Format, keys, places.format, window, cx));
        parts.extend((0..OPACITY).map(|index| self.field(index, places.fields[index], cx)));
        if let (Some(label), Some(field)) = (places.opacity_label, places.opacity_field) {
            let key = if self.opacity_in_bytes { "colorpanel.label.alpha" } else { "colorpanel.label.alpha.percent" };
            parts.push(self.format_button(Stop::OpacityFormat, &[key], label, window, cx));
            parts.push(self.field(OPACITY, field, cx));
        }
        let hex = ActionTexts::message(BUNDLE, "colorpicker.colorvaluepanel.hexlabel", &[], cx).unwrap_or_default();
        parts.push(self.label(hex, places.hex_label, window, cx).into_any_element());
        parts.push(self.field(HEX, places.hex, cx));
        parts.extend(places.recent.iter().enumerate().map(|(index, place)| self.recent_button(index, *place, window, cx)));

        // Presses elsewhere close it, and a drag goes on outside its part.
        let this = cx.entity();
        let bounds = placement.component_bounds(&style);
        let followed = self.dragging.map(|part| {
            let place = match part {
                Part::Square => places.square,
                Part::Hue => places.hue,
                Part::Opacity => places.opacity.unwrap_or_default(),
            };
            (part, place, origin + point(px(place.x as f32), px(place.y as f32)))
        });
        let closing = self.closing;
        let watch = canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let (pressed, moved, released) = (this.clone(), this.clone(), this);
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                    let at = (f32::from(event.position.x), f32::from(event.position.y));
                    if phase == DispatchPhase::Capture && !closing && !crate::ide_tooltip::contains(bounds, at) {
                        pressed.update(cx, |picker, cx| picker.close(true, window, cx));
                    }
                });
                let Some((part, place, origin)) = followed else { return };
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture && event.pressed_button == Some(MouseButton::Left) {
                        moved.update(cx, |picker, cx| picker.follow(part, place, origin, event.position, window, cx));
                    }
                });
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        released.update(cx, |picker, cx| {
                            picker.dragging = None;
                            cx.notify();
                        });
                    }
                });
            },
        )
        .absolute()
        .size(px(0.));
        let content = div()
            .relative()
            .w(px(places.width as f32))
            .h(px(places.height as f32))
            .overflow_hidden()
            .bg(style.fill)
            .occlude()
            .cursor_default()
            .children(parts)
            .child(watch);
        balloon::render(&style, &placement, self.shown, content.into_any_element(), window, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_let_in_only_their_values() {
        let filter = digits_filter(255);
        assert_eq!(filter("2", 1, "5"), Filtered::Insert("5".into()));
        assert_eq!(filter("25", 2, "6"), Filtered::Nothing);
        assert_eq!(filter("1", 0, "x"), Filtered::Insert(String::new()));
        assert_eq!(filter("", 0, "x"), Filtered::Nothing);
        let filter = hex_filter(HEX_DIGITS);
        assert_eq!(filter("FFFFF", 5, "a"), Filtered::Insert("A".into()));
        assert_eq!(filter("FFFFFF", 6, "a"), Filtered::Nothing);
        assert_eq!(filter("FFFFFF", 6, "#12ab34"), Filtered::Everything("12AB34".into()));
    }

    #[test]
    fn colors_picked_come_first_until_the_list_is_full() {
        let mut settings = ColorPickerSettings::default();
        for value in 0..20 {
            settings.remember(Color::rgb(value, 0, 0));
        }
        assert_eq!((settings.recent.len(), settings.recent[0]), (20, Color::rgb(19, 0, 0)));
        settings.remember(Color::rgb(3, 0, 0));
        assert_eq!((settings.recent.len(), settings.recent[0]), (20, Color::rgb(3, 0, 0)));
        settings.remember(Color::WHITE);
        assert_eq!(settings.recent[0], Color::rgb(3, 0, 0));
    }

    #[test]
    fn converts_between_the_formats() {
        let color = Color::rgb(0xCF, 0x8E, 0x6D);
        let [hue, saturation, brightness] = rgb_to_hsb(color);
        assert_eq!([round(hue * 360.), round(saturation * 100.), round(brightness * 100.)], [20, 47, 81]);
        assert_eq!(hsb_to_rgb(hue, saturation, brightness), color);
        assert_eq!(rgb_to_hsb(Color::rgb(9, 9, 9))[0], 0.);
        assert_eq!(hex_color("CF8E6D"), color);
        assert_eq!(hex_color("CF8E6D80"), Color { a: 0x80, ..color });
        assert_eq!(hex_color("FF"), Color::rgb(0, 0, 255));
    }

    struct Host(Option<Entity<ColorPicker>>);

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().children(self.0.clone())
        }
    }

    #[gpui::test]
    fn the_pipette_changes_the_color_as_it_goes(cx: &mut gpui::TestAppContext) {
        use crate::pipette::tests::{Fake, color_at};
        let screen = Rc::new(Fake::default());
        screen.pointer.set((10, 20));
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            cx.set_global(crate::pipette::PipetteScreen(screen.clone()));
        });
        let owner = cx.add_window(|_, _| Host(None));
        let before = Color::rgba(1, 2, 3, 100);
        let changes = Rc::new(std::cell::RefCell::new(Vec::new()));
        let picker = owner
            .update(cx, |host, window, cx| {
                let focus = cx.focus_handle();
                let picker = ColorPicker::open(Some(before), true, point(px(300.), px(10.)), focus, window, cx);
                host.0 = Some(picker.clone());
                cx.notify();
                picker
            })
            .expect("the window");
        let seen = changes.clone();
        cx.update(|cx| {
            let events = cx.subscribe(&picker, move |_, event, _| {
                if let ColorPickerEvent::Changed(color) = event {
                    seen.borrow_mut().push(*color);
                }
            });
            events.detach();
        });
        let start = |cx: &mut gpui::TestAppContext| {
            owner.update(cx, |_, window, cx| picker.update(cx, |picker, cx| picker.pick_from_screen(window, cx))).expect("the window");
            cx.run_until_parked();
            let window = cx.windows().into_iter().find(|window| *window != *owner).expect("the pipette's window");
            gpui::VisualTestContext::from_window(window, cx)
        };
        // It shows at once, and counts a little later.
        let mut pipette = start(cx);
        assert_eq!(cx.read(|cx| picker.read(cx).color), color_at(10, 20));
        assert!(changes.borrow().is_empty());
        cx.advance_clock(PIPETTE_DELAY);
        cx.run_until_parked();
        assert_eq!(changes.take(), [color_at(10, 20)]);
        pipette.simulate_keystrokes("escape");
        assert_eq!((changes.take(), cx.read(|cx| picker.read(cx).color)), (vec![before], before));
        assert_eq!(cx.windows().len(), 1);
        let mut pipette = start(cx);
        pipette.simulate_keystrokes("enter");
        assert_eq!((changes.take(), cx.read(|cx| picker.read(cx).color)), (vec![color_at(10, 20)], color_at(10, 20)));
        cx.advance_clock(2 * PIPETTE_DELAY);
        cx.run_until_parked();
        assert!(changes.borrow().is_empty());
        // The picker takes its pipette with it.
        start(cx);
        owner.update(cx, |_, window, cx| picker.update(cx, |picker, cx| picker.close(true, window, cx))).expect("the window");
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 1);
    }
}
