// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/ColorPanel.java
// - platform/platform-api/src/com/intellij/ui/RelativeFont.java

//! A field that shows a color and its hexadecimal digits, and opens a picker for another one.

use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext as _, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement as _, IntoElement,
    KeyDownEvent, MouseDownEvent, ParentElement as _, Pixels, Render, Styled as _, Subscription, Window, canvas, div, point, px,
};
use jolt_theme::Color;

use crate::color_picker::{ColorPicker, ColorPickerEvent};
use crate::form::{self, BorderedField, FIELD_INSETS};
use crate::help_tooltip::HelpTooltip;
use crate::popup_menu::ActionTexts;
use crate::text_field::{TextField, TextFieldStyle};
use crate::{ActiveTheme as _, hsla};

/// The columns of its text field.
const COLUMNS: usize = 9;
/// `RelativeFont.MULTIPLIER`: how much smaller a small font is.
const MULTIPLIER: f32 = 1.09;

/// The user picked this color.
pub struct ColorChosen(pub Color);

pub struct ColorPanel {
    field: Entity<TextField>,
    color: Option<Color>,
    enabled: bool,
    /// See [`Self::set_editable`].
    editable: bool,
    /// `setSupportTransparency`.
    with_opacity: bool,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    picker: Option<(Entity<ColorPicker>, Subscription)>,
}

impl EventEmitter<ColorChosen> for ColorPanel {}

impl Focusable for ColorPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.field.focus_handle(cx)
    }
}

fn font(cx: &App) -> gpui::Font {
    gpui::font(crate::fonts::monospaced(cx))
}

/// A gray that can be read on a color, and one that can be read less well: the text of an enabled and of a disabled field
/// (`updateSelectedColor`).
fn text_grays(color: Color) -> (Color, Color) {
    let gray = (0.212656 * f64::from(color.r) + 0.715158 * f64::from(color.g) + 0.072186 * f64::from(color.b)) as i32;
    let delta = match gray {
        ..0x20 => 0x60,
        0x20..0x50 => 0x40,
        0x50..0x80 => 0x20,
        0x80..0xB0 => -0x20,
        0xB0..0xE0 => -0x40,
        _ => -0x60,
    };
    let shade = |value: i32| Color::rgb(value as u8, value as u8, value as u8);
    (shade(gray + 2 * delta), shade(gray + delta))
}

impl ColorPanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| {
            let mut field = TextField::new(cx);
            field.set_read_only(true);
            field
        });
        Self { field, color: None, enabled: true, editable: true, with_opacity: false, bounds: Rc::default(), picker: None }
    }

    /// Its width (`getPreferredSize`).
    pub fn width(window: &Window, cx: &App) -> f32 {
        let m = f32::from(crate::text_metrics::java_string_width("m", &font(cx), cx.theme().ui_font_size / MULTIPLIER, window));
        COLUMNS as f32 * m + 2. * FIELD_INSETS
    }

    pub fn color(&self) -> Option<Color> {
        self.color
    }

    pub fn set_color(&mut self, color: Option<Color>, cx: &mut Context<Self>) {
        self.color = color;
        self.show(cx);
    }

    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.enabled = enabled;
        self.show(cx);
    }

    /// Whether another color can be picked; if not, it still shows its color (`setEditable`).
    pub fn set_editable(&mut self, editable: bool, cx: &mut Context<Self>) {
        self.editable = editable;
        self.show(cx);
    }

    fn takes_input(&self) -> bool {
        self.enabled && self.editable
    }

    pub fn set_with_opacity(&mut self, with_opacity: bool, cx: &mut Context<Self>) {
        self.with_opacity = with_opacity;
        self.show(cx);
    }

    /// The color it shows.
    fn shown(&self) -> Option<Color> {
        self.color.filter(|_| self.enabled)
    }

    fn show(&mut self, cx: &mut Context<Self>) {
        let text = self.shown().map(|color| color.to_hex(self.with_opacity)).unwrap_or_default();
        let enabled = self.takes_input();
        self.field.update(cx, |field, cx| {
            field.set_enabled(enabled, cx);
            if field.text() != text {
                field.set_text(&text, cx);
                field.move_to_end(cx);
            }
        });
        cx.notify();
    }

    /// `onPressed`.
    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.takes_input() {
            return;
        }
        let bounds = self.bounds.get();
        let middle = (f32::from(bounds.size.width) as i32 / 2) as f32;
        let at = point(bounds.origin.x + px(middle), bounds.bottom());
        let picker = ColorPicker::open(self.color, self.with_opacity, at, self.field.focus_handle(cx), window, cx);
        let events = cx.subscribe(&picker, |this, picker, event: &ColorPickerEvent, cx| match event {
            ColorPickerEvent::Changed(color) => {
                this.set_color(Some(*color), cx);
                cx.emit(ColorChosen(*color));
            }
            ColorPickerEvent::Closed => {
                if this.picker.as_ref().is_some_and(|(current, _)| *current == picker) {
                    this.picker = None;
                }
                cx.notify();
            }
        });
        self.picker = Some((picker, events));
        cx.notify();
    }
}

impl Render for ColorPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let background = self.shown().map_or_else(|| theme.color_or("Panel.background", 0x2B2D30), hsla);
        let on = self.shown().unwrap_or_else(|| {
            let [r, g, b] = crate::color_util::channels(theme.color_or("Panel.background", 0x2B2D30));
            Color::rgb(r, g, b)
        });
        let (text, dimmed) = text_grays(on);
        let style = TextFieldStyle {
            font: font(cx),
            font_size: theme.ui_font_size / MULTIPLIER,
            color: hsla(text),
            selection: hsla(dimmed),
            ..form::field_style(cx)
        };
        self.field.update(cx, |field, _| field.set_disabled_color(Some(hsla(dimmed))));
        let width = Self::width(window, cx);
        let takes_input = self.takes_input();
        let field =
            BorderedField::new(self.field.clone(), width).style(style).enabled(takes_input).editable(false).forced_background(background);
        let bounds = self.bounds.clone();
        let place = canvas(move |at, _, _| bounds.set(at), |_, _, _, _| {}).absolute().top_0().left_0().size_full();
        let id = ("color-panel", cx.entity_id());
        let element = div()
            .id(id)
            .relative()
            .w(px(width))
            .h(px(form::field_height(cx)))
            .child(field)
            .child(place)
            .when(takes_input, |element| {
                element
                    // `onPressed`, for any mouse button.
                    .on_any_mouse_down(
                        // After the field has taken the focus.
                        cx.listener(|_, _: &MouseDownEvent, window, cx| cx.defer_in(window, |this, window, cx| this.open(window, cx))),
                    )
                    .on_key_down(cx.listener(|_, event: &KeyDownEvent, window, cx| {
                        if event.keystroke.key == "space" && !event.keystroke.modifiers.modified() {
                            cx.stop_propagation();
                            cx.defer_in(window, |this, window, cx| this.open(window, cx));
                        }
                    }))
            })
            .children(self.picker.as_ref().map(|(picker, _)| picker.clone()));
        if takes_input {
            let text = ActionTexts::message("messages.UIBundle", "color.panel.select.color.tooltip.text", &[], cx).unwrap_or_default();
            HelpTooltip::new(text).install_on(element, id, window, cx)
        } else {
            element
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_stands_out_from_its_color() {
        let gray = |value: u8| Color::rgb(value, value, value);
        assert_eq!(text_grays(Color::rgb(0xCF, 0x8E, 0x6D)), (gray(0x59), gray(0x79)));
        assert_eq!(text_grays(gray(0)), (gray(0xC0), gray(0x60)));
    }
}
