// Copyright (c) 2005-2014, Michael Baranov. All rights reserved. Use of this source code is governed by the BSD 3-Clause license
// in crates/jolt-ui/microba/LICENSE.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community's libraries/microba:
// - src/com/michaelbaranov/microba/calendar/DatePicker.java
// - src/com/michaelbaranov/microba/calendar/ui/basic/BasicDatePickerUI.java

//! microba's `DatePicker` as IntelliJ's dialogs use it: a formatted text field holding the date,
//! and a button with the picker's icon after it.

use std::sync::Arc;

use chrono::TimeZone as _;
use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, InteractiveElement as _, IntoElement, ParentElement, Render,
    RenderImage, Styled, Subscription, Window, div,
};

use crate::button::Button;
use crate::form::BorderedField;
use crate::text_field::TextField;

/// The bundled icons (`Resource`'s PNGs).
pub const PICKER_ICON: &[u8] = include_bytes!("../microba/picker-16.png");

/// `DateTimeFormatManager.getDateFormat()`'s pattern, as Jolt formats dates.
const DATE_FORMAT: &str = "%d/%m/%Y";

/// A date picker (`DatePicker`, `PICKER_STYLE_FIELD_AND_BUTTON`).
pub struct DatePicker {
    /// The date in milliseconds, which a commit sets at midnight of the day typed or picked.
    date: Option<i64>,
    field: Entity<TextField>,
    enabled: bool,
    _subscriptions: Vec<Subscription>,
}

/// `DateFormat.format` of a time in milliseconds.
pub fn format_date(millis: i64) -> String {
    chrono::Local.timestamp_millis_opt(millis).single().map(|moment| moment.format(DATE_FORMAT).to_string()).unwrap_or_default()
}

/// `DateFormatter.stringToValue`: the text as a date in the field's pattern, at midnight.
pub fn parse_date(text: &str) -> Option<i64> {
    let date = chrono::NaiveDate::parse_from_str(text.trim(), DATE_FORMAT).ok()?;
    let midnight = date.and_hms_opt(0, 0, 0)?;
    chrono::Local.from_local_datetime(&midnight).earliest().map(|moment| moment.timestamp_millis())
}

impl DatePicker {
    /// A picker of `date` (`new DatePicker()` holds the moment it was made).
    pub fn new(date: i64, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| {
            let mut field = TextField::new(cx);
            // `JFormattedTextField.setValue` sets the text, the caret after it.
            field.set_text(&format_date(date), cx);
            field.move_to_end(cx);
            field
        });
        let focus = field.read(cx).focus_handle(cx);
        // `JFormattedTextField.COMMIT_OR_REVERT` on losing the focus.
        let blur = cx.on_blur(&focus, window, |this, _, cx| this.commit_or_revert(cx));
        Self { date: Some(date), field, enabled: true, _subscriptions: vec![blur] }
    }

    pub fn date(&self) -> Option<i64> {
        self.date
    }

    /// `setDate`: the date, shown in the field.
    pub fn set_date(&mut self, date: i64, cx: &mut Context<Self>) {
        self.date = Some(date);
        let text = format_date(date);
        self.field.update(cx, |field, cx| {
            field.set_text(&text, cx);
            field.move_to_end(cx);
        });
        cx.notify();
    }

    /// `setEnabled`: the field and the button with it.
    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.enabled = enabled;
        self.field.update(cx, |field, cx| field.set_enabled(enabled, cx));
        cx.notify();
    }

    pub fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.field.read(cx).focus_handle(cx)
    }

    /// `JFormattedTextField.isEdited`: the text isn't the date's.
    fn edited(&self, cx: &App) -> bool {
        self.date.map(format_date).as_deref() != Some(self.field.read(cx).text())
    }

    /// `commitEdit`: the text, when it is a date, becomes the picker's; whether it was one.
    fn commit(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(date) = parse_date(self.field.read(cx).text()) else { return false };
        self.set_date(date, cx);
        true
    }

    /// `COMMIT_OR_REVERT`: a text that isn't a date goes back to the date's.
    fn commit_or_revert(&mut self, cx: &mut Context<Self>) {
        if self.edited(cx) && !self.commit(cx) {
            let text = self.date.map(format_date).unwrap_or_default();
            self.field.update(cx, |field, cx| {
                field.set_text(&text, cx);
                field.move_to_end(cx);
            });
        }
    }

    /// The field's width for `date`: its text's with the field's insets and the caret
    /// (`JTextField` with no columns), and the button's (`DarculaButtonUI`'s least width).
    pub fn preferred_width(date: i64, window: &Window, cx: &App) -> (f32, f32) {
        let theme = crate::ActiveTheme::theme(cx);
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let text = f32::from(crate::text_metrics::java_string_width(&format_date(date), &font, theme.ui_font_size, window));
        let margins = crate::form::field_margins();
        let field = text + 2. * crate::form::FIELD_INSETS + f32::from(margins.left + margins.right) + 1.;
        (field.ceil(), Button::width("", window, cx))
    }
}

/// The picker's icon, and its disabled look through the theme's gray filter
/// (`LookAndFeel.getDisabledIcon`), as images for gpui.
fn picker_images(cx: &App) -> Option<(Arc<RenderImage>, Arc<RenderImage>)> {
    let filter = crate::ActiveTheme::theme(cx).gray_filter();
    let decoded = image::load_from_memory_with_format(PICKER_ICON, image::ImageFormat::Png).ok()?.to_rgba8();
    let to_render = |mut pixels: image::RgbaImage| {
        // gpui's images are BGRA.
        for pixel in pixels.pixels_mut() {
            pixel.0.swap(0, 2);
        }
        Arc::new(RenderImage::new(vec![image::Frame::new(pixels)]))
    };
    let mut gray = decoded.clone();
    for pixel in gray.pixels_mut() {
        let [r, g, b, a] = pixel.0;
        let filtered = filter.filter(jolt_theme::Color::rgba(r, g, b, a));
        pixel.0 = [filtered.r, filtered.g, filtered.b, filtered.a];
    }
    Some((to_render(decoded), to_render(gray)))
}

impl Render for DatePicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (field_width, button_width) = Self::preferred_width(self.date.unwrap_or_default(), window, cx);
        let images = window.use_keyed_state("date-picker-images", cx, |_, cx| picker_images(cx)).read(cx).clone();
        let image = images.map(|(enabled, disabled)| if self.enabled { enabled } else { disabled });
        div()
            .flex()
            .flex_none()
            // `JFormattedTextField.CommitAction`: Enter commits an edited text and stops there;
            // else it goes on to the dialog's default button.
            .capture_action(cx.listener(|this, _: &crate::dialog::ConfirmDialog, window, cx| {
                if this.field.read(cx).is_focused(window) && this.edited(cx) {
                    this.commit(cx);
                    cx.stop_propagation();
                }
            }))
            .child(BorderedField::new(self.field.clone(), field_width).enabled(self.enabled))
            .child(
                Button::new("date-picker-button", "")
                    .image(image)
                    .focusable(false)
                    .enabled(self.enabled)
                    .min_width(button_width)
                    .unported(),
            )
    }
}
