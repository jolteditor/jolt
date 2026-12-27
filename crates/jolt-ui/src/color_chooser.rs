// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ui/ColorPicker.java
// - platform/platform-impl/src/com/intellij/ui/SlideComponent.java

//! The dialog that chooses a color (`ColorPicker.showDialog`): a wheel of hues and saturations, a slider for the brightness and one
//! for the opacity, fields for the values, and the colors chosen before. [`Picking`] opens the picker's balloon, or this dialog where
//! there is no room for that.

mod paint;

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, InteractiveElement as _,
    IntoElement, MouseDownEvent, MouseMoveEvent, ParentElement as _, Pixels, Point, Render, RenderImage, ScrollEvent, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, canvas, div, point, px, size,
};
use jolt_theme::Color;

use crate::balloon::Position;
use crate::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerSettings};
use crate::color_util::{hsb_to_rgb, rgb_to_hsb};
use crate::combo_box::{ComboBox, ComboBoxEvent};
use crate::dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper};
use crate::form::{self, BorderedField};
use crate::help_tooltip::HelpTooltip;
use crate::ide_tooltip::{IdeTooltips, TooltipLook};
use crate::mouse_drag::track_drag;
use crate::pipette::{self, Look, Pipette, PipetteEvent};
use crate::popup_menu::ActionTexts;
use crate::text_field::{Filtered, TextField, TextFieldEvent, TextFilter};
use crate::text_metrics::java_string_width;
use crate::wheel::{SCROLL_AMOUNT, Wheel};
use crate::{ActiveTheme as _, FontMetrics};

const BUNDLE: &str = "messages.IdeBundle";
/// How long a text rests before it counts (`update`).
const UPDATE_DELAY: Duration = Duration::from_millis(300);
/// How long a color that the pipette is over waits before it counts (`updatePipette`).
const PIPETTE_DELAY: Duration = Duration::from_millis(300);
/// `ColorPicker`'s border, above and at the sides.
const BORDER: f32 = 5.;
/// `ColorPreviewComponent.getPreferredSize`, the pipette's button beside it and the border over the fields.
const PREVIEW: (f32, f32) = (100., 32.);
const PIPETTE: f32 = 16.;
const FIELDS_TOP: f32 = 10.;
/// The preferred width of the label after a field, and the strut after that.
const UNIT: f32 = 14.;
const STRUT: f32 = 2.;
/// `ColorWheelPanel`'s border above and below, and the least size of the wheel in it.
const WHEEL_BORDER: f32 = 5.;
const WHEEL: f32 = 300.;
/// `SlideComponent`: how wide it is, its `OFFSET`, and what it keeps free at its end.
const SLIDER: f32 = 22.;
const OFFSET: i32 = 11;
const END: i32 = 12;
/// `RecentColorsComponent`: its size, its rows and columns and how far these are apart.
const RECENT: (f32, f32) = (10. * 30. + 13., 62. + 3.);
const COLUMNS: i32 = 10;
const ROWS: i32 = 2;
const CELL: i32 = 31;
/// The most colors it keeps.
const MOST_RECENT: usize = 20;
/// The least size of a dialog that has room for the picker's balloon (`isEnoughSpaceToShowPopup`).
const ROOM_FOR_PICKER: f32 = 500.;

/// The fields, in their order.
const HEX: usize = 3;

/// The parts that follow the mouse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    Wheel,
    Brightness,
    Opacity,
}

/// The user chose this color, and may go on to another.
pub struct ColorChanged(pub Color);

/// The dialog's content (`ColorPicker`).
pub struct ColorChooser {
    /// `myColor`, with the opacity it came with.
    color: Color,
    /// What the wheel shows (`ColorWheel`): the hue, the saturation and the brightness, and the opacity.
    hsb: [f32; 3],
    opacity: u8,
    with_opacity: bool,
    /// Whether the opacity's hint says it in percent.
    in_percent: bool,
    /// The sliders' values, up to 255.
    brightness_value: i32,
    opacity_value: i32,
    /// Red, green and blue (or what stands for them) and the hexadecimal digits.
    fields: [Entity<TextField>; 4],
    format: Entity<ComboBox>,
    recent: Vec<Color>,
    dragging: Option<Part>,
    /// The slider under the mouse, which says its value, and its hint.
    hinted: Option<Part>,
    hints: IdeTooltips,
    places: [Rc<Cell<Bounds<Pixels>>>; 3],
    turns: Wheel,
    typed: Option<(usize, Task<()>)>,
    /// The pipette while it picks a color from the screen, and the color that it is over, until it counts.
    pipette: Option<(Entity<Pipette>, Subscription)>,
    coming: Option<Task<()>>,
    image: Option<((f32, u32, u8), Arc<RenderImage>)>,
    width: f32,
    /// The fields' widths, from the texts they had when they were laid out.
    field_widths: [f32; 4],
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ColorChanged> for ColorChooser {}

impl Focusable for ColorChooser {
    /// `getPreferredFocusedComponent`.
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.fields[HEX].focus_handle(cx)
    }
}

/// `NumberDocument`: up to three digits of a number that is at most `most`.
fn digits_filter(most: u32) -> TextFilter {
    Rc::new(move |rest, at, typed| {
        let typed = typed.strip_prefix('#').unwrap_or(typed);
        if rest.chars().count() + typed.chars().count() > 3 {
            return Filtered::Nothing;
        }
        let digits: String = typed.chars().filter(char::is_ascii_digit).collect();
        let whole: String = rest.chars().take(at).chain(digits.chars()).chain(rest.chars().skip(at)).collect();
        if whole.parse::<u32>().is_ok_and(|value| value > most) { Filtered::Nothing } else { Filtered::Insert(digits) }
    })
}

/// `NumberDocument` for hexadecimal digits.
fn hex_filter() -> TextFilter {
    Rc::new(|rest, _, typed| {
        let typed = typed.strip_prefix('#').unwrap_or(typed);
        if rest.chars().count() + typed.chars().count() > 6 {
            return Filtered::Nothing;
        }
        Filtered::Insert(typed.chars().filter(char::is_ascii_hexdigit).collect::<String>().to_uppercase())
    })
}

/// The value of a slider `length` long whose pointer is at `at` (`pointerValueToValue`), as far as the pointer goes.
fn slider_value(at: i32, length: i32) -> i32 {
    let at = at.max(OFFSET).min(length - END) - OFFSET;
    let proportion = (length - OFFSET - END) as f32 / 255.;
    (at as f32 / proportion + 0.5).floor() as i32
}

/// Where its pointer is for a value (`valueToPointerValue`).
fn slider_pointer(value: i32, length: i32) -> i32 {
    let proportion = (length - OFFSET - END) as f32 / 255.;
    OFFSET + (value as f32 * proportion) as i32
}

/// The hue and the saturation at a point, from the middle of a wheel that is `size` across; none for a press beside it.
fn on_wheel(x: i32, y: i32, size: i32, dragged: bool) -> Option<(f32, f32)> {
    let distance = (f64::from(x * x + y * y)).sqrt() / f64::from(size / 2);
    let mut hue = -f64::from(y).atan2(f64::from(x)) / (2. * std::f64::consts::PI);
    if hue < 0. {
        hue += 1.;
    }
    (dragged || distance <= 1.).then_some((hue as f32, distance.min(1.) as f32))
}

/// The look of a slider's hint (`updateBalloonText`).
fn hint_look(position: Position, cx: &App) -> TooltipLook {
    let (_, fill, _) = crate::editor_hint::info_colors(cx);
    let theme = cx.theme();
    let border = theme
        .editor_scheme()
        .color("HINT_BORDER")
        .map_or_else(|| gpui::rgb(if theme.is_dark() { 0x5A5D63 } else { 0xC9CCD6 }).into(), crate::hsla);
    TooltipLook { style: crate::editor_hint::plain_style(fill, border, cx), position }
}

impl ColorChooser {
    pub fn new(color: Option<Color>, with_opacity: bool, in_percent: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let settings = cx.try_global::<ColorPickerSettings>().cloned().unwrap_or_default();
        // `getMostRecentColor`: the last one of those kept.
        let color = color.or_else(|| settings.recent.last().copied()).unwrap_or(Color::WHITE);
        let fields: [Entity<TextField>; 4] = std::array::from_fn(|_| cx.new(TextField::new));
        fields[HEX].update(cx, |field, _| field.set_filter(hex_filter()));
        let mut subscriptions = Vec::new();
        for (index, field) in fields.iter().enumerate() {
            subscriptions.push(cx.subscribe_in(field, window, move |this, field, _: &TextFieldEvent, window, cx| {
                if field.read(cx).was_edited() {
                    this.update_later(index, window, cx);
                }
                cx.notify();
            }));
            let focus = field.focus_handle(cx);
            let gained = field.clone();
            subscriptions.push(cx.on_focus(&focus, window, move |_, _, cx| gained.update(cx, |field, cx| field.select_all(cx))));
            subscriptions.push(cx.on_blur(&focus, window, move |this, _, cx| {
                this.typed = None;
                this.take_typed(index, cx);
            }));
        }
        let text = |key: &str, cx: &App| ActionTexts::message(BUNDLE, key, &[], cx).unwrap_or_default();
        let formats = vec![text("colorpicker.format.rgb", cx), text("colorpicker.format.hsb", cx)];
        let format = cx.new(|cx| {
            let mut format = ComboBox::new(formats, usize::from(settings.chooser_hsb), cx);
            // `ComboBox`'s own renderer, in no grid that would give it a minimum.
            format.set_default_renderer();
            format
        });
        subscriptions.push(cx.subscribe_in(&format, window, |this, _, event: &ComboBoxEvent, window, cx| {
            let ComboBoxEvent::Changed(index) = event;
            let hsb = *index == 1;
            cx.default_global::<ColorPickerSettings>().chooser_hsb = hsb;
            this.show_values(cx);
            this.set_filters(cx);
            this.lay_out(window, cx);
            cx.notify();
        }));
        let mut this = Self {
            color,
            hsb: [1., 0., 1.],
            opacity: 0,
            with_opacity,
            in_percent,
            brightness_value: 0,
            opacity_value: 0,
            fields,
            format,
            recent: settings.recent,
            dragging: None,
            hinted: None,
            hints: IdeTooltips::default(),
            places: Default::default(),
            turns: Wheel::default(),
            typed: None,
            pipette: None,
            coming: None,
            image: None,
            width: 0.,
            field_widths: [0.; 4],
            _subscriptions: subscriptions,
        };
        this.set_filters(cx);
        this.show_values(cx);
        this.show_digits(cx);
        this.show_on_wheel(color);
        this.opacity_value = i32::from(color.a);
        this.lay_out(window, cx);
        let top = this.top_width(window, cx);
        this.width = top.max(WHEEL + SLIDER).max(RECENT.0) + 2. * BORDER;
        this
    }

    fn is_hsb(&self, cx: &App) -> bool {
        self.format.read(cx).selected() == 1
    }

    /// `getColor`.
    pub fn color(&self) -> Color {
        if self.opacity == 255 { self.color } else { Color { a: self.opacity, ..self.color } }
    }

    /// Its preferred size.
    pub fn size(&self, cx: &App) -> gpui::Size<f32> {
        let opacity = if self.with_opacity { SLIDER } else { 0. };
        let wheel = WHEEL + opacity + 2. * WHEEL_BORDER;
        size(self.width, BORDER + PREVIEW.1 + FIELDS_TOP + form::field_height(cx) + wheel + RECENT.1)
    }

    fn set_filters(&mut self, cx: &mut Context<Self>) {
        let most = if self.is_hsb(cx) { [359, 100, 100] } else { [255; 3] };
        for (field, most) in self.fields.iter().zip(most) {
            field.update(cx, |field, _| field.set_filter(digits_filter(most)));
        }
    }

    /// `applyColor`: the values in the first three fields.
    fn show_values(&mut self, cx: &mut Context<Self>) {
        let values = if self.is_hsb(cx) {
            let [hue, saturation, brightness] = rgb_to_hsb(self.color);
            [(360. * hue) as i32, (100. * saturation) as i32, (100. * brightness) as i32]
        } else {
            [self.color.r, self.color.g, self.color.b].map(i32::from)
        };
        for (field, value) in self.fields.iter().zip(values) {
            field.update(cx, |field, cx| {
                field.set_text(&value.to_string(), cx);
                field.move_to_end(cx);
            });
        }
    }

    /// `applyColorToHEX`.
    fn show_digits(&mut self, cx: &mut Context<Self>) {
        let digits = self.color.to_hex(false).to_uppercase();
        self.fields[HEX].update(cx, |field, cx| {
            field.set_text(&digits, cx);
            field.move_to_end(cx);
        });
    }

    /// `ColorWheelPanel.setColor`, but for the opacity's slider.
    fn show_on_wheel(&mut self, color: Color) {
        self.hsb = rgb_to_hsb(color);
        self.opacity = color.a;
        self.brightness_value = 255 - (self.hsb[2] * 255.) as i32;
    }

    /// `setColor`: takes a color from elsewhere, which the wheel shows as well.
    fn set_color(&mut self, color: Color, cx: &mut Context<Self>) {
        self.take(color, cx);
        self.show_on_wheel(color);
    }

    /// Picks a color from the screen (`myPicker`), or gives the one before back.
    fn pick_from_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let before = self.color();
        let pipette = Pipette::pick(Look::WithIcon, window, cx);
        let events = cx.subscribe(&pipette, move |this, _, event: &PipetteEvent, cx| {
            let color = match *event {
                PipetteEvent::Updated(color) => {
                    this.coming = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(PIPETTE_DELAY).await;
                        this.update(cx, |this, cx| this.set_color(color, cx)).ok();
                    }));
                    return;
                }
                PipetteEvent::Picked(color) => color,
                PipetteEvent::Cancelled => before,
            };
            (this.pipette, this.coming) = (None, None);
            this.set_color(color, cx);
        });
        self.pipette = Some((pipette, events));
    }

    /// `colorChanged`: takes a color from the wheel, a slider or the colors chosen before.
    fn take(&mut self, color: Color, cx: &mut Context<Self>) {
        cx.notify();
        if color == self.color {
            return;
        }
        self.color = color;
        self.show_values(cx);
        self.show_digits(cx);
        cx.emit(ColorChanged(color));
    }

    /// `ColorWheel.setHSBValue`: what it shows is the color made of these, which a black one leaves nothing of.
    fn take_hsb(&mut self, [hue, saturation, brightness]: [f32; 3], opacity: u8, cx: &mut Context<Self>) {
        let color = Color { a: opacity, ..hsb_to_rgb(hue, saturation, brightness) };
        self.hsb = rgb_to_hsb(color);
        self.opacity = opacity;
        self.take(color, cx);
    }

    fn update_later(&mut self, field: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.fields[field].focus_handle(cx).is_focused(window) {
            return;
        }
        let update = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(UPDATE_DELAY).await;
            this.update(cx, |this, cx| this.take_typed(field, cx)).ok();
        });
        self.typed = Some((field, update));
    }

    /// `validateAndUpdatePreview`: the color in the fields.
    fn take_typed(&mut self, field: usize, cx: &mut Context<Self>) {
        let color = if field == HEX {
            Color::from_hex(self.fields[HEX].read(cx).text()).map(|color| Color { a: self.opacity, ..color })
        } else {
            self.numbers(cx)
        };
        let Some(mut color) = color else { return };
        if self.with_opacity {
            color.a = self.opacity_value as u8;
        }
        if color == self.color {
            return;
        }
        self.color = color;
        self.show_on_wheel(color);
        if field == HEX {
            self.show_values(cx)
        } else {
            self.show_digits(cx)
        }
        cx.emit(ColorChanged(color));
        cx.notify();
    }

    /// `gatherRGB`.
    fn numbers(&self, cx: &App) -> Option<Color> {
        let number = |index: usize| self.fields[index].read(cx).text().parse::<u16>().ok();
        let [first, second, third] = [number(0)?, number(1)?, number(2)?];
        if self.is_hsb(cx) {
            return Some(hsb_to_rgb(f32::from(first) / 360., f32::from(second) / 100., f32::from(third) / 100.));
        }
        let channel = |value: u16| u8::try_from(value).ok();
        Some(Color::rgb(channel(first)?, channel(second)?, channel(third)?))
    }

    /// A slider's length and value (`SlideComponent`).
    fn slider(&self, part: Part) -> (i32, i32) {
        match part {
            Part::Opacity => ((self.width - 2. * BORDER) as i32, self.opacity_value),
            _ => (WHEEL as i32, self.brightness_value),
        }
    }

    /// Puts a slider's pointer somewhere (`processMouse`).
    fn slide(&mut self, part: Part, pointer: i32, cx: &mut Context<Self>) {
        let (length, _) = self.slider(part);
        let value = slider_value(pointer, length);
        let [hue, saturation, brightness] = self.hsb;
        if part == Part::Opacity {
            self.opacity_value = value;
            if self.opacity != value as u8 {
                self.take_hsb(self.hsb, value as u8, cx);
            }
        } else {
            self.brightness_value = value;
            let new = 1. - value as f32 / 255.;
            if new != brightness {
                self.take_hsb([hue, saturation, new], self.opacity, cx);
            }
        }
        cx.notify();
    }

    /// Follows the mouse, at `position` in the window.
    fn follow(&mut self, part: Part, position: Point<Pixels>, dragged: bool, window: &mut Window, cx: &mut Context<Self>) {
        let at = position - self.places[part as usize].get().origin;
        let (x, y) = (f32::from(at.x).floor() as i32, f32::from(at.y).floor() as i32);
        if part != Part::Wheel {
            self.slide(part, if part == Part::Opacity { x } else { y }, cx);
            self.show_hint(part, window, cx);
            return;
        }
        let size = paint::wheel_size();
        let middle = paint::WHEEL_INSET + size / 2;
        if let Some((hue, saturation)) = on_wheel(x - middle, y - middle, size, dragged) {
            self.take_hsb([hue, saturation, self.hsb[2]], self.opacity, cx);
        }
    }

    /// The text of a slider's hint.
    fn hint_text(&self, part: Part, cx: &App) -> SharedString {
        let key = if part == Part::Opacity { "colorpicker.opacity.slider.title" } else { "colorpicker.brightness.slider.title" };
        let title = ActionTexts::message(BUNDLE, key, &[], cx).unwrap_or_default();
        let (_, value) = self.slider(part);
        // `Unit.formatValue`.
        if part == Part::Opacity && self.in_percent {
            format!("{title}: {}%", (100. / 255. * value as f32) as i32).into()
        } else {
            format!("{title}: {value}").into()
        }
    }

    /// `updateBalloonText`.
    fn show_hint(&mut self, part: Part, window: &mut Window, cx: &mut Context<Self>) {
        self.hinted = Some(part);
        let text = self.hint_text(part, cx);
        let (length, value) = self.slider(part);
        let pointer = px(slider_pointer(value, length) as f32);
        let across = part == Part::Opacity;
        let at = self.places[part as usize].get().origin + if across { point(pointer, px(0.)) } else { point(px(0.), pointer) };
        let theme = cx.theme();
        let font = gpui::Font { weight: FontWeight::BOLD, ..crate::fonts::ui_font(&theme.ui_font_family) };
        let width = f32::from(java_string_width(&text, &font, theme.ui_font_size, window));
        let height = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::BOLD, cx).height as f32;
        let look = hint_look(if across { Position::Above } else { Position::AtLeft }, cx);
        self.hints.show_hint(part as u64, at, (width, height), look, |this: &mut Self| &mut this.hints, window, cx);
    }

    fn hide_hint(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hinted = None;
        self.hints.hide_now(true, |this: &mut Self| &mut this.hints, window, cx);
    }

    /// The color of the cell under a point of the recent colors (`RecentColorsComponent.getColor`), which count from their middle.
    fn recent_at(recent: &[Color], x: f32, y: f32) -> Option<Color> {
        let (x, y) = (x.floor() as i32 - 2, y.floor() as i32 - 2);
        // Java's division cuts towards zero: a little before the first cell is still on it.
        let (column, row) = ((x / CELL).min(COLUMNS - 1), (y / CELL).min(ROWS - 1));
        let index = (row >= 0 && column >= 0).then_some((column + row * COLUMNS) as usize)?;
        recent.get(index).copied()
    }

    /// `appendRecentColor` and `saveRecentColors`.
    fn remember(&mut self, cx: &mut Context<Self>) {
        if !self.recent.contains(&self.color) {
            self.recent.push(self.color);
        }
        self.recent.drain(..self.recent.len().saturating_sub(MOST_RECENT));
        cx.default_global::<ColorPickerSettings>().recent = self.recent.clone();
    }

    fn label_width(text: &str, window: &Window, cx: &App) -> f32 {
        let theme = cx.theme();
        f32::from(java_string_width(text, &crate::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size, window))
    }

    /// Lays the fields out by their texts. Other texts don't do that: a text field ends what they would lay out anew
    /// (`JTextField.isValidateRoot`). Only other labels around the fields do, those of another format.
    fn lay_out(&mut self, window: &Window, cx: &App) {
        let width = |field: &Entity<TextField>| form::width_around(Self::label_width(field.read(cx).text(), window, cx), cx);
        self.field_widths = self.fields.each_ref().map(width);
    }

    fn labels(&self, cx: &App) -> [(SharedString, SharedString); 3] {
        let text = |key: &str| ActionTexts::message(BUNDLE, key, &[], cx).unwrap_or_default();
        if self.is_hsb(cx) {
            [
                (text("colorpicker.label.hue"), "\u{B0}".into()),
                (text("colorpicker.label.saturation"), "%".into()),
                (text("colorpicker.label.brightness"), "%".into()),
            ]
        } else {
            ["red", "green", "blue"].map(|name| (text(&format!("colorpicker.label.{name}")), SharedString::default()))
        }
    }

    /// The width that the row with the fields asks for.
    fn top_width(&self, window: &Window, cx: &App) -> f32 {
        let values: f32 = self
            .labels(cx)
            .iter()
            .enumerate()
            .map(|(index, (label, _))| Self::label_width(label, window, cx) + self.field_widths[index] + UNIT + STRUT)
            .sum();
        let digits = Self::label_width("#", window, cx) + self.field_widths[HEX];
        values + self.format.read(cx).preferred_width(window, cx) + digits
    }

    /// The preview, the pipette and the fields (`buildTopPanel`).
    fn top(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let inner = self.width - 2. * BORDER;
        let color = self.color;
        let mut parts = Vec::new();
        let pipette = pipette::button("pipette", window, cx).absolute().left(px(BORDER)).top(px(BORDER)).w(px(PIPETTE)).h(px(PREVIEW.1));
        parts.push(pipette.on_click(cx.listener(|this, _, window, cx| this.pick_from_screen(window, cx))).into_any_element());
        parts.push(
            div()
                .absolute()
                .left(px(BORDER + PIPETTE))
                .top(px(BORDER))
                .w(px(inner - PIPETTE))
                .h(px(PREVIEW.1))
                .child(filling(move |bounds, window, _| paint::paint_preview(bounds, color, window)))
                .into_any_element(),
        );
        let height = form::field_height(cx);
        let top = BORDER + PREVIEW.1 + FIELDS_TOP;
        let theme = cx.theme();
        let foreground = theme.color_or("Label.foreground", 0xD1D3D9);
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
        // `BoxLayout`: centered from half the height down, cut to whole pixels.
        let label_top = height as i32 / 2 - metrics.height / 2;
        let baseline = top as i32 + metrics.label_baseline(label_top, metrics.height);
        let mut x = BORDER;
        for (index, (label, unit)) in self.labels(cx).into_iter().enumerate() {
            let label_width = Self::label_width(&label, window, cx);
            parts.push(form::text_at(label, x, baseline, cx.theme().ui_font_size, foreground, cx).into_any_element());
            x += label_width;
            let width = self.field_widths[index];
            parts.push(self.field(index, x, top, width));
            x += width;
            parts.push(form::text_at(unit, x, baseline, cx.theme().ui_font_size, foreground, cx).into_any_element());
            x += UNIT + STRUT;
        }
        let width = self.format.read(cx).preferred_width(window, cx);
        parts.push(div().absolute().left(px(x)).top(px(top)).w(px(width)).h(px(height)).child(self.format.clone()).into_any_element());
        let width = self.field_widths[HEX];
        let x = BORDER + inner - width - Self::label_width("#", window, cx);
        parts.push(form::text_at("#", x, baseline, cx.theme().ui_font_size, foreground, cx).into_any_element());
        parts.push(self.field(HEX, BORDER + inner - width, top, width));
        parts
    }

    fn field(&self, index: usize, x: f32, top: f32, width: f32) -> AnyElement {
        div().absolute().left(px(x)).top(px(top)).child(BorderedField::new(self.fields[index].clone(), width)).into_any_element()
    }

    /// The wheel and the sliders, which all follow the mouse once pressed.
    fn part(&mut self, part: Part, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let place = self.places[part as usize].clone();
        let (length, value) = self.slider(part);
        let pointer = slider_pointer(value, length);
        let hsb = self.hsb;
        let image = (part == Part::Wheel).then(|| self.wheel_image(window)).flatten();
        let element = div()
            .id(match part {
                Part::Wheel => "wheel",
                Part::Brightness => "brightness",
                Part::Opacity => "opacity",
            })
            .absolute()
            .left(bounds.origin.x)
            .top(bounds.origin.y)
            .w(bounds.size.width)
            .h(bounds.size.height)
            .child(canvas(move |bounds, _, _| place.set(bounds), |_, _, _, _| {}).absolute().size_full())
            .child(filling(move |bounds, window, cx| match part {
                Part::Wheel => paint::paint_wheel(bounds, image.clone(), hsb, window),
                _ => paint::paint_slider(bounds, pointer, part == Part::Brightness, window, cx),
            }))
            // No component of its own: a press leaves the focus where it is.
            .on_any_mouse_down(cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                window.prevent_default();
                this.dragging = Some(part);
                this.follow(part, event.position, false, window, cx);
            }));
        if part == Part::Wheel {
            return element.into_any_element();
        }
        element
            .on_mouse_move(cx.listener(move |this, _: &MouseMoveEvent, window, cx| {
                if this.dragging.is_none() {
                    this.show_hint(part, window, cx);
                }
            }))
            .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                if *hovered {
                    this.show_hint(part, window, cx);
                } else if this.hinted == Some(part) {
                    this.hide_hint(window, cx);
                }
            }))
            .on_scroll(cx.listener(move |this, event: &ScrollEvent, window, cx| {
                cx.stop_propagation();
                let units = this.turns.turn(&event.delta) * SCROLL_AMOUNT;
                if units != 0 {
                    let (length, value) = this.slider(part);
                    this.slide(part, slider_pointer(value, length) + units, cx);
                    if this.hinted == Some(part) {
                        window.refresh();
                    }
                }
            }))
            .into_any_element()
    }

    /// The wheel's picture (`ColorWheelImageProducer`), made anew for another brightness.
    fn wheel_image(&mut self, window: &Window) -> Option<Arc<RenderImage>> {
        let scale = window.scale_factor();
        let key = (scale, self.hsb[2].to_bits(), self.opacity);
        if self.image.as_ref().is_none_or(|(other, _)| *other != key) {
            self.image = paint::wheel(self.hsb[2], self.opacity, scale).map(|image| (key, image));
        }
        self.image.as_ref().map(|(_, image)| image.clone())
    }

    fn recent_colors(&self, top: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let inner = self.width - 2. * BORDER;
        let left = ((inner - RECENT.0) as i32 / 2) as f32;
        let colors = self.recent.clone();
        let place: Rc<Cell<Bounds<Pixels>>> = Rc::default();
        let (measured, pressed) = (place.clone(), place);
        let element = div()
            .id("recent-colors")
            .absolute()
            .left(px(BORDER))
            .top(px(top))
            .w(px(inner))
            .h(px(RECENT.1))
            .child(canvas(move |bounds, _, _| measured.set(bounds), |_, _, _, _| {}).absolute().size_full())
            .child(filling(move |bounds, window, _| paint::paint_recent(bounds, left, &colors, window)))
            .on_any_mouse_down(cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                window.prevent_default();
                let at = event.position - pressed.get().origin;
                if let Some(color) = Self::recent_at(&this.recent, f32::from(at.x) - left, at.y.into()) {
                    this.set_color(color, cx);
                }
            }));
        let recent = self.recent.clone();
        let tooltip = HelpTooltip::by_place(move |at, cx| {
            let color = Self::recent_at(&recent, f32::from(at.x) - left, at.y.into())?;
            let opacity = format!("{:.2}", f32::from(color.a) / 255.);
            let values = [color.r.to_string(), color.g.to_string(), color.b.to_string(), opacity];
            ActionTexts::message(BUNDLE, "colorpicker.recent.color.tooltip", &values.each_ref().map(String::as_str), cx)
        });
        tooltip.install_on(element, "recent-colors", window, cx).into_any_element()
    }
}

/// Paints all over the element that it is in.
fn filling(paint: impl Fn(Bounds<Pixels>, &mut Window, &mut App) + 'static) -> impl IntoElement {
    canvas(|_, _, _| {}, move |bounds, _, window, cx| paint(bounds, window, cx)).absolute().size_full()
}

impl Render for ColorChooser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let whole = self.size(cx);
        let inner = self.width - 2. * BORDER;
        let mut parts = self.top(window, cx);
        let top = BORDER + PREVIEW.1 + FIELDS_TOP + form::field_height(cx) + WHEEL_BORDER;
        let bounds = |x: f32, y: f32, width: f32, height: f32| Bounds::new(point(px(x), px(y)), size(px(width), px(height)));
        parts.push(self.part(Part::Wheel, bounds(BORDER, top, inner - SLIDER, WHEEL), window, cx));
        parts.push(self.part(Part::Brightness, bounds(BORDER + inner - SLIDER, top, SLIDER, WHEEL), window, cx));
        if self.with_opacity {
            parts.push(self.part(Part::Opacity, bounds(BORDER, top + WHEEL, inner, SLIDER), window, cx));
        }
        parts.push(self.recent_colors(whole.height - RECENT.1, window, cx));
        let hint = self.hints.painted().and_then(|key| {
            let part = if key == Part::Opacity as u64 { Part::Opacity } else { Part::Brightness };
            let text = self.hint_text(part, cx);
            let theme = cx.theme();
            let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::BOLD, cx);
            let (foreground, size) = (theme.color_or("Label.foreground", 0xD1D3D9), theme.ui_font_size);
            let text = form::text_at(text, 0., metrics.label_baseline(0, metrics.height), size, foreground, cx);
            self.hints.render(text.font_weight(FontWeight::BOLD).into_any_element(), window, cx)
        });
        let dragged = |this: &mut Self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>| {
            if let Some(part) = this.dragging {
                this.follow(part, event.position, true, window, cx);
            }
        };
        let follows = track_drag(cx.entity(), dragged, |this, _, _, _| this.dragging = None);
        div().relative().flex_none().w(px(whole.width)).h(px(whole.height)).children(parts).child(follows).children(hint)
    }
}

/// What the dialog asks for (`ColorPicker.showDialog`).
pub struct ColorChooserOptions {
    pub title: SharedString,
    /// The color it starts with; none is the last one chosen.
    pub color: Option<Color>,
    pub with_opacity: bool,
    /// Whether the opacity's hint says it in percent.
    pub in_percent: bool,
    /// Its button copies the color's digits rather than choosing it (no listeners).
    pub copies: bool,
}

impl ColorChooserOptions {
    pub fn new(title: impl Into<SharedString>, color: Option<Color>) -> Self {
        Self { title: title.into(), color, with_opacity: false, in_percent: false, copies: false }
    }

    /// Opens the dialog over `parent`: `on_change` gets each color on the way, and `on_close` the chosen one, if any.
    pub fn show(
        self,
        parent: &mut Window,
        on_change: impl Fn(Color, &mut App) + 'static,
        on_close: impl FnOnce(Option<Color>, &mut App) + 'static,
        cx: &mut App,
    ) {
        let content = cx.new(|cx| ColorChooser::new(self.color, self.with_opacity, self.in_percent, parent, cx));
        cx.subscribe(&content, move |_, event: &ColorChanged, cx| on_change(event.0, cx)).detach();
        let text = |key: &str, otherwise: &str| {
            ActionTexts::message(BUNDLE, key, &[], cx).unwrap_or_else(|| SharedString::from(otherwise.to_owned()))
        };
        let choose = if self.copies { text("button.copy", "Copy") } else { text("button.choose", "Choose") };
        let options = DialogOptions {
            buttons: vec![DialogButton::new("Cancel"), DialogButton::default(crate::mnemonic::replace_mnemonic_ampersand(&choose))],
            focus: Some(content.focus_handle(cx)),
            resizable: false,
            ..DialogOptions::new(self.title, content.clone(), content.read(cx).size(cx))
        };
        let close = move |result, cx: &mut App| {
            let color = (result == DialogResult::Button(1)).then(|| {
                content.update(cx, |content, cx| {
                    content.remember(cx);
                    content.color()
                })
            });
            // `doOKAction`.
            if let Some(color) = color.filter(|_| self.copies) {
                crate::clipboard::write(color.to_hex(false).to_uppercase(), cx);
            }
            on_close(color, cx);
        };
        DialogWrapper::open(options, parent, close, cx);
    }
}

/// What a component picks its color with (`ColorPicker.showColorPickerPopup`).
#[derive(Default)]
pub struct Picking(Option<(Entity<ColorPicker>, Subscription)>);

impl Picking {
    /// Opens the picker that points at `at` in the window, and hands each color to `picked`. A dialog too small for it opens the
    /// one of this module, which only hands over the color chosen. `this` finds what this
    /// returns in its owner.
    #[expect(clippy::too_many_arguments, reason = "what `showColorPickerPopup` is told")]
    pub fn open<V: 'static>(
        color: Option<Color>,
        with_opacity: bool,
        at: Point<Pixels>,
        focus: FocusHandle,
        this: fn(&mut V) -> &mut Self,
        picked: fn(&mut V, Color, &mut Context<V>),
        window: &mut Window,
        cx: &mut Context<V>,
    ) -> Self {
        // `isEnoughSpaceToShowPopup`.
        let is_dialog = matches!(window.root::<DialogWrapper>(), Some(Some(_)));
        let room = window.bounds().size.map(f32::from);
        if is_dialog && (room.width < ROOM_FOR_PICKER || room.height < ROOM_FOR_PICKER) {
            let title = ActionTexts::message(BUNDLE, "dialog.title.choose.color", &[], cx).unwrap_or_else(|| "Choose Color".into());
            let owner = cx.weak_entity();
            let chosen = move |color: Option<Color>, cx: &mut App| {
                if let Some(color) = color {
                    owner.update(cx, |owner, cx| picked(owner, color, cx)).ok();
                }
            };
            let options = ColorChooserOptions { with_opacity, ..ColorChooserOptions::new(title, color) };
            options.show(window, |_, _| {}, chosen, cx);
            return Self::default();
        }
        let picker = ColorPicker::open(color, with_opacity, at, focus, window, cx);
        let events = cx.subscribe(&picker, move |owner, picker, event: &ColorPickerEvent, cx| match event {
            ColorPickerEvent::Changed(color) => picked(owner, *color, cx),
            ColorPickerEvent::Closed => {
                let picking = this(owner);
                if picking.0.as_ref().is_some_and(|(current, _)| *current == picker) {
                    picking.0 = None;
                }
                cx.notify();
            }
        });
        cx.notify();
        Self(Some((picker, events)))
    }

    /// The picker, for its owner to add to its element.
    pub fn element(&self) -> Option<Entity<ColorPicker>> {
        self.0.as_ref().map(|(picker, _)| picker.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::help_tooltip::describe_shown;
    use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext};

    const BLUE: Color = Color { r: 0x35, g: 0x74, b: 0xF0, a: 255 };

    fn chooser(settings: ColorPickerSettings, cx: &mut TestAppContext) -> (Entity<ColorChooser>, VisualTestContext) {
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            cx.set_global(settings);
            cx.set_global(ActionTexts {
                text: Rc::new(|_, _| None),
                description: Rc::new(|_| None),
                message: Rc::new(|_, key| (key == "colorpicker.recent.color.tooltip").then(|| "{0} {1} {2} {3}".into())),
            });
        });
        let (chooser, cx) = cx.add_window_view(|window, cx| ColorChooser::new(Some(BLUE), true, false, window, cx));
        cx.run_until_parked_with_frame();
        (chooser, cx)
    }

    fn texts(chooser: &Entity<ColorChooser>, cx: &mut VisualTestContext) -> String {
        cx.run_until_parked_with_frame();
        cx.update(|_, cx| chooser.read(cx).fields.iter().map(|field| field.read(cx).text().to_owned()).collect::<Vec<_>>().join(" "))
    }

    #[gpui::test]
    fn the_pipette_changes_the_color_as_it_goes(cx: &mut TestAppContext) {
        use crate::pipette::tests::{Fake, color_at};
        let screen = Rc::new(Fake::default());
        screen.pointer.set((10, 20));
        cx.update(|cx| cx.set_global(pipette::PipetteScreen(screen)));
        let (chooser, mut cx) = chooser(ColorPickerSettings::default(), cx);
        let owner = cx.update(|window, _| window.window_handle());
        let start = |cx: &mut VisualTestContext| {
            cx.simulate_click(point(px(BORDER + 3.), px(BORDER + 3.)), Modifiers::default());
            cx.run_until_parked();
            let window = cx.windows().into_iter().find(|window| *window != owner).expect("the pipette's window");
            VisualTestContext::from_window(window, cx)
        };
        // The pixel in the middle of its picture is two further than the pointer. It counts after a while, on the wheel too.
        let mut pipette = start(&mut cx);
        assert_eq!(cx.read(|cx| chooser.read(cx).color), BLUE);
        cx.advance_clock(PIPETTE_DELAY);
        cx.run_until_parked();
        assert_eq!(texts(&chooser, &mut cx), "12 22 7 0C1607");
        assert_eq!(cx.read(|cx| chooser.read(cx).hsb), rgb_to_hsb(color_at(12, 22)));
        pipette.simulate_keystrokes("escape");
        assert_eq!(cx.read(|cx| (chooser.read(cx).color, chooser.read(cx).hsb)), (BLUE, rgb_to_hsb(BLUE)));
        assert_eq!(cx.windows().len(), 1);
        let mut pipette = start(&mut cx);
        // Any button takes it, as it goes down.
        pipette.simulate_mouse_down(point(px(5.), px(5.)), MouseButton::Right, Modifiers::default());
        assert_eq!((cx.read(|cx| chooser.read(cx).color), cx.windows().len()), (color_at(12, 22), 1));
    }

    fn at(chooser: &Entity<ColorChooser>, part: Part, x: f32, y: f32, cx: &mut VisualTestContext) -> Point<Pixels> {
        cx.update(|_, cx| chooser.read(cx).places[part as usize].get().origin) + point(px(x), px(y))
    }

    fn press(chooser: &Entity<ColorChooser>, part: Part, x: f32, y: f32, cx: &mut VisualTestContext) -> String {
        let at = at(chooser, part, x, y, cx);
        cx.simulate_click(at, Modifiers::default());
        texts(chooser, cx)
    }

    #[test]
    fn fields_let_in_only_their_values() {
        let filter = digits_filter(255);
        assert_eq!(filter("2", 1, "5"), Filtered::Insert("5".into()));
        assert_eq!(filter("25", 2, "6"), Filtered::Nothing);
        assert_eq!(filter("", 0, "#1x2"), Filtered::Insert("12".into()));
        assert_eq!(filter("123", 3, "1"), Filtered::Nothing);
        let filter = hex_filter();
        assert_eq!(filter("FFFFF", 5, "a"), Filtered::Insert("A".into()));
        assert_eq!(filter("FFFFFF", 6, "a"), Filtered::Nothing);
        assert_eq!(filter("", 0, "#12ab34"), Filtered::Insert("12AB34".into()));
    }

    #[test]
    fn sliders_go_from_one_end_to_the_other() {
        for length in [300, 393] {
            assert_eq!([slider_value(0, length), slider_value(length, length)], [0, 255]);
            assert_eq!([slider_pointer(0, length), slider_pointer(255, length)], [OFFSET, length - END]);
        }
    }

    /// `ColorPicker` sets its color once more as it gets its size, which would change one that didn't stay the same.
    #[test]
    fn colors_come_back_from_the_wheel_the_same() {
        for most in 1..=255u8 {
            for (g, b) in [(most, most), (most / 2, 0), (0, most / 3), (most / 5 * 4, most / 7)] {
                let color = Color::rgb(most, g, b);
                let [hue, saturation, brightness] = rgb_to_hsb(color);
                assert_eq!(hsb_to_rgb(hue, saturation, brightness), color);
            }
        }
    }

    #[gpui::test]
    fn the_wheel_and_the_sliders_choose(cx: &mut TestAppContext) {
        let (chooser, mut cx) = chooser(ColorPickerSettings::default(), cx);
        let cx = &mut cx;
        assert_eq!(texts(&chooser, cx), "53 116 240 3574F0");
        assert_eq!(press(&chooser, Part::Wheel, 200., 100., cx), "240 211 123 F0D37B");
        // Beside the wheel.
        assert_eq!(press(&chooser, Part::Wheel, 10., 10., cx), "240 211 123 F0D37B");
        assert_eq!(press(&chooser, Part::Wheel, 150., 150., cx), "240 240 240 F0F0F0");
        assert_eq!(press(&chooser, Part::Wheel, 50., 250., cx), "6 64 240 0640F0");
        assert_eq!(press(&chooser, Part::Brightness, 10., 0., cx), "6 68 255 0644FF");
        assert_eq!(press(&chooser, Part::Brightness, 10., 100., cx), "4 46 173 042EAD");
        assert_eq!(press(&chooser, Part::Brightness, 10., 200., cx), "2 22 81 021651");
        press(&chooser, Part::Opacity, 0., 10., cx);
        assert_eq!(cx.update(|_, cx| chooser.read(cx).color().a), 0);
        // A drag that leaves the wheel stays on its edge.
        let from = at(&chooser, Part::Wheel, 200., 100., cx);
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(point(px(2000.), from.y), MouseButton::Left, Modifiers::default());
        let saturation = cx.update(|_, cx| chooser.read(cx).hsb[1]);
        assert_eq!(saturation, 1.);
        cx.simulate_mouse_up(from, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(from, None, Modifiers::default());
        assert_eq!(cx.update(|_, cx| chooser.read(cx).hsb[1]), 1.);
    }

    #[gpui::test]
    fn a_slider_says_its_value(cx: &mut TestAppContext) {
        let (chooser, mut cx) = chooser(ColorPickerSettings::default(), cx);
        let cx = &mut cx;
        let hinted = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            cx.update(|_, cx| {
                let chooser = chooser.read(cx);
                chooser.hinted.map(|part| chooser.slider(part).1)
            })
        };
        let on = at(&chooser, Part::Brightness, 10., 150., cx);
        cx.simulate_mouse_move(on, None, Modifiers::default());
        assert_eq!(hinted(cx), Some(15));
        cx.simulate_mouse_down(on, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(on + point(px(0.), px(50.)), MouseButton::Left, Modifiers::default());
        assert_eq!(hinted(cx), Some(174));
        cx.simulate_mouse_up(on, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(point(px(1.), px(1.)), None, Modifiers::default());
        assert_eq!(hinted(cx), None);
    }

    #[gpui::test]
    fn typing_changes_the_color_a_little_later(cx: &mut TestAppContext) {
        let (chooser, mut cx) = chooser(ColorPickerSettings::default(), cx);
        let cx = &mut cx;
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        cx.update(|window, cx| window.focus(&chooser.focus_handle(cx), cx));
        cx.run_until_parked_with_frame();
        // All of it is selected.
        cx.simulate_input("ff0080");
        cx.advance_clock(Duration::from_secs(1));
        assert_eq!(texts(&chooser, cx), "255 0 128 FF0080");
    }

    #[gpui::test]
    fn colors_chosen_before(cx: &mut TestAppContext) {
        let recent = vec![Color::rgb(255, 0, 0), BLUE];
        let (chooser, mut cx) = chooser(ColorPickerSettings { recent, ..Default::default() }, cx);
        let cx = &mut cx;
        let last = at(&chooser, Part::Opacity, 0., 0., cx).y + px(SLIDER);
        let left = cx.update(|_, cx| (chooser.read(cx).width - RECENT.0) / 2.).trunc();
        let cell = |index: f32| point(px(left + 17. + index * 31.), last + px(17.));
        let tip = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            cx.advance_clock(Duration::from_millis(1300));
            cx.run_until_parked();
            cx.update(|_, cx| describe_shown(cx)).first().map(|shown| shown.split('\t').next().unwrap_or_default().to_owned())
        };
        cx.simulate_mouse_move(cell(0.), None, Modifiers::default());
        assert_eq!(tip(cx).as_deref(), Some("255 0 0 1.00"));
        cx.simulate_mouse_move(cell(3.), None, Modifiers::default());
        assert_eq!(tip(cx), None);
        cx.simulate_click(cell(0.), Modifiers::default());
        assert_eq!(texts(&chooser, cx), "255 0 0 FF0000");
        // It goes to the end of the list, once.
        cx.update(|_, cx| chooser.update(cx, |chooser, cx| chooser.remember(cx)));
        assert_eq!(cx.update(|_, cx| cx.global::<ColorPickerSettings>().recent.len()), 2);
        cx.update(|_, cx| chooser.update(cx, |chooser, cx| (chooser.take(Color::BLACK, cx), chooser.remember(cx))));
        assert_eq!(cx.update(|_, cx| cx.global::<ColorPickerSettings>().recent.last().copied()), Some(Color::BLACK));
    }
}
