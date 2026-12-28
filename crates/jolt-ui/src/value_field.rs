// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/components/fields/IntegerField.java
// - platform/platform-api/src/com/intellij/ui/components/fields/CommaSeparatedIntegersField.java
// - platform/platform-api/src/com/intellij/ui/components/fields/valueEditors/AbstractValueEditor.java
// - platform/platform-api/src/com/intellij/ui/components/fields/valueEditors/TextFieldValueEditor.java
// - platform/platform-api/src/com/intellij/ui/components/fields/valueEditors/IntegerValueEditor.java
// - platform/platform-api/src/com/intellij/ui/components/fields/valueEditors/CommaSeparatedIntegersValueEditor.java

//! A text field for a value, a whole number or several of them, which has a red outline while its text is none. What is wrong is for
//! the page that has the field to say, once it is applied ([`ValueEditor::check`]). A form's own field for a number, which says it as
//! it is typed, is [`IntTextField`](crate::int_text_field::IntTextField).

use std::ops::RangeInclusive;

use gpui::{App, Entity, IntoElement, RenderOnce, SharedString, Window};

use crate::form::{BorderedField, Outline};
use crate::int_text_field::formatted;
use crate::popup_menu::ActionTexts;
use crate::text_field::TextField;

/// What a text says, and how the value is written (`ValueEditor`).
pub trait ValueEditor {
    type Value: Clone + PartialEq;

    /// The value of a text, or what is wrong with it.
    fn parse(&self, text: &str, cx: &App) -> Result<Self::Value, SharedString>;

    fn text_of(&self, value: &Self::Value) -> String;

    /// The value of a text that has none, and of a value that isn't valid.
    fn default(&self) -> Self::Value;

    fn is_valid(&self, value: &Self::Value) -> bool;

    /// Whether an empty text has the outline if it has no value (`isShowError`).
    fn outlines_empty(&self) -> bool {
        true
    }

    fn value(&self, field: &Entity<TextField>, cx: &App) -> Self::Value {
        self.parse(field.read(cx).text(), cx).unwrap_or_else(|_| self.default())
    }

    fn set_value(&self, field: &Entity<TextField>, value: Self::Value, cx: &mut App) {
        let value = if self.is_valid(&value) { value } else { self.default() };
        let text = self.text_of(&value);
        field.update(cx, |field, cx| field.set_text(&text, cx));
    }

    /// What to say about a wrong text as it is applied, after the value's `name` (`validateContent`).
    fn check(&self, field: &Entity<TextField>, name: Option<&str>, cx: &App) -> Result<Self::Value, String> {
        self.parse(field.read(cx).text(), cx).map_err(|wrong| match name {
            Some(name) => format!("{name} {wrong}"),
            None => wrong.to_string(),
        })
    }
}

/// A whole number (`IntegerField`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Integer {
    pub range: RangeInclusive<i32>,
    pub default: i32,
    /// An empty text is the default, which is written so (`setCanBeEmpty`).
    pub can_be_empty: bool,
}

impl Integer {
    /// A number in `range`, whose start is the default.
    pub fn new(range: RangeInclusive<i32>) -> Self {
        Self { default: *range.start(), range, can_be_empty: false }
    }
}

impl ValueEditor for Integer {
    type Value = i32;

    fn parse(&self, text: &str, cx: &App) -> Result<i32, SharedString> {
        let message = |key, args: &[&str]| ActionTexts::message("messages.ApplicationBundle", key, args, cx).unwrap_or_default();
        if text.is_empty() {
            return if self.can_be_empty { Ok(self.default) } else { Err(message("integer.field.value.expected", &[])) };
        }
        let Ok(value) = text.parse() else { return Err(message("integer.field.value.not.a.number", &[text])) };
        if self.range.contains(&value) {
            return Ok(value);
        }
        let numbers = [value, *self.range.start(), *self.range.end()].map(formatted);
        Err(message("integer.field.value.out.of.range", &numbers.each_ref().map(String::as_str)))
    }

    fn text_of(&self, value: &i32) -> String {
        if self.can_be_empty && *value == self.default { String::new() } else { value.to_string() }
    }

    fn default(&self) -> i32 {
        self.default
    }

    fn is_valid(&self, value: &i32) -> bool {
        self.range.contains(value) || *value == self.default
    }

    fn outlines_empty(&self) -> bool {
        false
    }
}

/// Whole numbers with commas between them, sorted (`CommaSeparatedIntegersField`). An empty text is none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Integers {
    pub range: RangeInclusive<i32>,
    pub default: Vec<i32>,
}

impl Integers {
    pub fn new(range: RangeInclusive<i32>) -> Self {
        Self { range, default: Vec::new() }
    }
}

impl ValueEditor for Integers {
    type Value = Vec<i32>;

    fn parse(&self, text: &str, _: &App) -> Result<Vec<i32>, SharedString> {
        // `String.split` leaves out what is empty at the end, and the spaces are the commas'.
        let mut parts: Vec<&str> = text.split(',').collect();
        let count = parts.len();
        for (index, part) in parts.iter_mut().enumerate() {
            *part = if index > 0 { part.trim_ascii_start() } else { part };
            *part = if index + 1 < count { part.trim_ascii_end() } else { part };
        }
        while parts.last().is_some_and(|part| part.is_empty()) {
            parts.pop();
        }
        let number = |part: &str| {
            // These two aren't in a bundle.
            let value: i32 = part.parse().map_err(|_| format!("Value '{part}' is not an integer number"))?;
            let (least, most) = (self.range.start(), self.range.end());
            if self.range.contains(&value) { Ok(value) } else { Err(format!("Value {value} is out of range {least}..{most}")) }
        };
        let mut values = parts.into_iter().map(number).collect::<Result<Vec<_>, _>>()?;
        values.sort_unstable();
        Ok(values)
    }

    fn text_of(&self, value: &Vec<i32>) -> String {
        value.iter().map(i32::to_string).collect::<Vec<_>>().join(", ")
    }

    fn default(&self) -> Vec<i32> {
        self.default.clone()
    }

    fn is_valid(&self, _: &Vec<i32>) -> bool {
        true
    }
}

/// The field of a value.
#[derive(IntoElement)]
pub struct ValueField<E: ValueEditor + 'static> {
    field: Entity<TextField>,
    width: f32,
    editor: E,
}

impl<E: ValueEditor + 'static> ValueField<E> {
    pub fn new(field: Entity<TextField>, width: f32, editor: E) -> Self {
        Self { field, width, editor }
    }
}

impl<E: ValueEditor + 'static> RenderOnce for ValueField<E> {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let text = self.field.read(cx).text();
        let is_wrong = (!text.is_empty() || self.editor.outlines_empty()) && self.editor.parse(text, cx).is_err();
        BorderedField::new(self.field, self.width).outline(is_wrong.then_some(Outline::Error))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext as _, TestAppContext};

    use super::*;

    #[gpui::test]
    fn values_are_read_and_written(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            let field = cx.new(TextField::new);
            let mut number = Integer::new(1..=60);
            let mut value = |number: &Integer, text: &str| {
                field.update(cx, |field, cx| field.set_text(text, cx));
                (number.value(&field, cx), number.check(&field, None, cx).is_ok())
            };
            assert_eq!([value(&number, "15"), value(&number, "+15"), value(&number, "61")], [(15, true), (15, true), (1, false)]);
            assert_eq!([value(&number, ""), value(&number, " 15"), value(&number, "x")], [(1, false); 3]);
            (number.default, number.can_be_empty) = (0, true);
            assert_eq!(value(&number, ""), (0, true));
            number.set_value(&field, 0, cx);
            assert_eq!(field.read(cx).text(), "");
            number.set_value(&field, 90, cx);
            assert_eq!(field.read(cx).text(), "");
            number.set_value(&field, 9, cx);
            assert_eq!(field.read(cx).text(), "9");

            let numbers = Integers::new(0..=100);
            let mut check = |text: &str| {
                field.update(cx, |field, cx| field.set_text(text, cx));
                numbers.check(&field, Some("Guides:"), cx)
            };
            assert_eq!(check("80 ,20,  40,"), Ok(vec![20, 40, 80]));
            assert_eq!([check(""), check(",")], [Ok(Vec::new()), Ok(Vec::new())]);
            assert_eq!(check("20, 101"), Err("Guides: Value 101 is out of range 0..100".into()));
            assert_eq!([check(" 20"), check(",20")].map(|it| it.is_err()), [true; 2]);
            numbers.set_value(&field, vec![1, 2], cx);
            assert_eq!(field.read(cx).text(), "1, 2");
        });
    }
}
