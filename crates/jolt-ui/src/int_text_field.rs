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
    App, Entity, Focusable as _, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled as _, Window,
    div,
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
    shows_errors: bool,
}

/// What a field's `ComponentValidator` keeps between frames.

/// The number in `field`, if its text is one in `range` (`getValidatedIntValue`): other texts
/// leave the setting as it was.
pub fn value(field: &Entity<TextField>, range: Option<&RangeInclusive<i32>>, cx: &App) -> Option<i32> {
    parse(field.read(cx).text(), range)
}

/// Whether `field` has another text than `value`'s: what `bindIntText` binds are the texts, so a wrong one is a change too.
pub fn is_changed(field: &Entity<TextField>, value: impl ToString, cx: &App) -> bool {
    field.read(cx).text() != value.to_string()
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
        Self { field, width, range: None, keyboard_step: None, enabled: true, shows_errors: true }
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

    /// Shows nothing about a wrong text, as on a page that doesn't call `DialogPanel.registerValidators`.
    pub fn without_errors(mut self) -> Self {
        self.shows_errors = false;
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
        let error = self.error(cx).filter(|_| self.shows_errors);
        let id = ("int-text-field", self.field.entity_id().as_u64());
        let tooltip = window.use_keyed_state(id, cx, |_, cx| {
            // The page is gone, or shows something else.
            cx.on_release(|tooltip: &mut ValidationTooltip, cx| tooltip.close(cx)).detach();
            ValidationTooltip::default()
        });
        let wrong = error.clone().filter(|_| self.enabled).map(|message| (message.to_string(), false));
        let (field, tooltip) = (self.field.read(cx), tooltip.read(cx));
        let popup = tooltip.over(wrong, self.field.focus_handle(cx), field.text(), FIELD_INSETS);
        let mut element = div().relative().flex_none();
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
