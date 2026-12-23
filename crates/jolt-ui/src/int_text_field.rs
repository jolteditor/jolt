// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ui/dsl/builder/impl/RowImpl.kt (intTextField)
// - platform/platform-api/src/com/intellij/ui/dsl/builder/textField.kt (bindIntText)
// - platform/platform-api/src/com/intellij/openapi/ui/ComponentValidator.java

//! A form's field for a whole number (`Row.intTextField`): outlined in red while its text isn't
//! one in its range, with the reason in a popup over it while it has the focus or the mouse is
//! over it, and the up and down keys changing the number where it has a step.

use std::ops::RangeInclusive;

use gpui::{
    App, Entity, InteractiveElement as _, IntoElement, MouseDownEvent, ParentElement as _, RenderOnce, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, canvas, div,
};

use crate::form::{BorderedField, FIELD_INSETS, Outline};
use crate::popup_menu::ActionTexts;
use crate::text_field::{TextField, TextFieldKey};
use crate::validation_popup::ValidationTooltip;

#[derive(IntoElement)]
pub struct IntTextField {
    field: Entity<TextField>,
    width: f32,
    range: Option<RangeInclusive<i32>>,
    keyboard_step: Option<i32>,
    enabled: bool,
}

/// What a field's `ComponentValidator` keeps between frames.
#[derive(Default)]
struct Validator {
    tooltip: ValidationTooltip,
    hovered: bool,
    focused: bool,
    /// The text last checked: a new one brings a popup back that a click closed.
    text: String,
    /// The popup was closed by a press elsewhere (`setCancelOnMouseOutCallback`).
    dismissed: bool,
}

/// The number in `field`, if its text is one in `range` (`getValidatedIntValue`): other texts
/// leave the setting as it was.
pub fn value(field: &Entity<TextField>, range: Option<&RangeInclusive<i32>>, cx: &App) -> Option<i32> {
    parse(field.read(cx).text(), range)
}

fn parse(text: &str, range: Option<&RangeInclusive<i32>>) -> Option<i32> {
    text.parse().ok().filter(|value| range.is_none_or(|range| range.contains(value)))
}

/// A number as `MessageFormat` writes it, its thousands apart.
fn formatted(value: i32) -> String {
    let digits = value.unsigned_abs().to_string();
    let mut text = String::new();
    if value < 0 {
        text.push('-');
    }
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

/// The number after a press of an arrow key, kept in the range.
fn stepped(text: &str, step: i32, range: Option<&RangeInclusive<i32>>) -> Option<i32> {
    let value = text.parse::<i32>().ok()?.wrapping_add(step);
    Some(range.map_or(value, |range| value.clamp(*range.start(), *range.end())))
}

impl IntTextField {
    pub fn new(field: Entity<TextField>, width: f32) -> Self {
        Self { field, width, range: None, keyboard_step: None, enabled: true }
    }

    /// The numbers it takes.
    pub fn range(mut self, range: RangeInclusive<i32>) -> Self {
        self.range = Some(range);
        self
    }

    /// How much the up and down keys change the number by.
    pub fn keyboard_step(mut self, step: i32) -> Self {
        self.keyboard_step = Some(step);
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// What is wrong with the text (`validationOnInput`).
    fn error(&self, cx: &App) -> Option<SharedString> {
        let text = self.field.read(cx).text();
        if parse(text, self.range.as_ref()).is_some() {
            return None;
        }
        let message = |key, args: &[&str]| ActionTexts::message("messages.UIBundle", key, args, cx).unwrap_or_default();
        Some(match (&self.range, parse(text, None)) {
            (Some(range), Some(_)) => message("please.enter.a.number.from.0.to.1", &[&formatted(*range.start()), &formatted(*range.end())]),
            _ => message("please.enter.a.number", &[]),
        })
    }
}

impl RenderOnce for IntTextField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let error = self.error(cx);
        let id = ("int-text-field", self.field.entity_id().as_u64());
        let validator = window.use_keyed_state(id, cx, |_, cx| {
            // The page is gone, or shows something else.
            cx.on_release(|validator: &mut Validator, cx| validator.tooltip.close(cx)).detach();
            Validator::default()
        });
        let focused = self.field.read(cx).has_focus(window);
        let text = self.field.read(cx).text().to_owned();
        let shows = validator.update(cx, |validator, _| {
            if text != validator.text || focused && !validator.focused {
                validator.dismissed = false;
            }
            // `focusLost` hides the popup, though the mouse may be over the field.
            validator.dismissed |= validator.focused && !focused;
            validator.text = text;
            validator.focused = focused;
            (focused || validator.hovered) && !validator.dismissed
        });
        let wanted = error.clone().filter(|_| shows && self.enabled).map(|message| (message.to_string(), false));
        let popup = {
            let (validator, pressed) = (validator.clone(), validator.clone());
            canvas(
                move |bounds, window, cx| {
                    validator.update(cx, |validator, cx| validator.tooltip.show(wanted, bounds.origin, FIELD_INSETS, window, cx));
                },
                move |bounds, (), window, _| {
                    window.on_mouse_event(move |event: &MouseDownEvent, phase, _, cx| {
                        if phase.capture() && !bounds.contains(&event.position) {
                            pressed.update(cx, |validator, cx| {
                                if !validator.dismissed {
                                    validator.dismissed = true;
                                    cx.notify();
                                }
                            });
                        }
                    });
                },
            )
            .absolute()
            .size_full()
        };
        let mut element = div().id(id).relative().flex_none().on_hover(move |hovered, _, cx| {
            validator.update(cx, |validator, cx| {
                validator.hovered = *hovered;
                validator.dismissed &= !*hovered;
                cx.notify();
            });
        });
        if let Some(step) = self.keyboard_step.filter(|_| self.enabled) {
            let (field, range) = (self.field.clone(), self.range.clone());
            element = element.capture_action(move |key: &TextFieldKey, _, cx| {
                // `KeyEvent.VK_UP` and `VK_DOWN`, whatever the modifiers.
                let step = match key.key.rsplit('-').next() {
                    Some("up") => step,
                    Some("down") => -step,
                    _ => return,
                };
                if let Some(value) = stepped(field.read(cx).text(), step, range.as_ref()) {
                    field.update(cx, |field, cx| {
                        field.set_text(&value.to_string(), cx);
                        // `JTextComponent.setText` leaves the caret behind the text.
                        field.move_to_end(cx);
                    });
                    cx.stop_propagation();
                }
            });
        }
        element.child(popup).child(BorderedField::new(self.field, self.width).enabled(self.enabled).outline(error.map(|_| Outline::Error)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_checked_and_stepped() {
        assert_eq!(parse("12", None), Some(12));
        assert_eq!(parse(" 12", None), None);
        assert_eq!(parse("", None), None);
        assert_eq!(parse("5001", Some(&(0..=5000))), None);
        assert_eq!(stepped("4950", 100, Some(&(0..=5000))), Some(5000));
        assert_eq!(stepped("50", -100, Some(&(0..=5000))), Some(0));
        assert_eq!(stepped("x", 100, None), None);
        assert_eq!((formatted(500), formatted(5000), formatted(-1234567)), ("500".into(), "5,000".into(), "-1,234,567".into()));
    }
}
