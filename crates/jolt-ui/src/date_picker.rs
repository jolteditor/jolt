// Copyright (c) 2005-2014, Michael Baranov. All rights reserved. Use of this source code is governed by the BSD 3-Clause license
// in crates/jolt-ui/microba/LICENSE.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community's libraries/microba:
// - src/com/michaelbaranov/microba/calendar/DatePicker.java
// - src/com/michaelbaranov/microba/calendar/ui/basic/BasicDatePickerUI.java

//! microba's `DatePicker` as IntelliJ's dialogs use it: a formatted text field holding the date,
//! and a button with the picker's icon after it, which shows the calendar under the picker in a
//! popup menu's window (`PopupMenuWithoutItems`, heavyweight).

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use chrono::{Datelike as _, TimeZone as _};
use gpui::{
    App, AppContext as _, Bounds, Context, Entity, FocusHandle, Focusable as _, InteractiveElement as _, IntoElement, KeyDownEvent,
    ParentElement, Pixels, Render, RenderImage, Styled, Subscription, Window, WindowHandle, canvas, div, px,
};

use crate::calendar_pane::{CalendarEvent, CalendarPane};

use crate::button::Button;
use crate::form::BorderedField;
use crate::spinner::ESCAPE_REVERTS;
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
    /// The calendar's window while it shows, and the picker's bounds in its window.
    popup: Option<Rc<Cell<Option<WindowHandle<CalendarPopup>>>>>,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// The width it is given, if not the one it asks for.
    width: Option<f32>,
    _subscriptions: Vec<Subscription>,
}

/// The calendar's popup (`popup.add(calendarPane, BorderLayout.CENTER)`).
pub struct CalendarPopup {
    pane: Entity<CalendarPane>,
}

/// `PopupMenu.borderInsets` (6, 1): above and below, and the border's width at the sides.
const POPUP_INSETS_Y: f32 = 6.;
const POPUP_INSETS_X: f32 = 1.;

impl Render for CalendarPopup {
    fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let background = crate::ActiveTheme::theme(&**cx).color_or("PopupMenu.background", 0x26282C);
        // The window draws the border in a dark theme on macOS, else the content does.
        let border = crate::popup_window::content_border(Some(crate::popup_window::default_border(cx)), cx);
        div()
            .size_full()
            .bg(background)
            .when_some(border, |frame, color| frame.border_1().border_color(color))
            .pt(px(POPUP_INSETS_Y - if border.is_some() { 1. } else { 0. }))
            .pl(px(POPUP_INSETS_X - if border.is_some() { 1. } else { 0. }))
            .child(self.pane.clone())
    }
}

/// The day of a time in milliseconds, in the local zone.
fn day_of(millis: i64) -> Option<chrono::NaiveDate> {
    chrono::Local.timestamp_millis_opt(millis).single().map(|moment| moment.date_naive())
}

/// Midnight of a day, in milliseconds.
fn midnight(day: chrono::NaiveDate) -> Option<i64> {
    let midnight = day.and_hms_opt(0, 0, 0)?;
    chrono::Local.from_local_datetime(&midnight).earliest().map(|moment| moment.timestamp_millis())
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
        Self { date: Some(date), field, enabled: true, popup: None, bounds: Rc::default(), width: None, _subscriptions: vec![blur] }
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

    /// `showPopup(true)`: the calendar under the picker, on the field's date (`keepTime`: the
    /// date its text parses to), holding the focus; `showPopup(false)` closes it.
    pub fn show_popup(&mut self, visible: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(popup) = self.popup.take().and_then(|popup| popup.take()) {
            popup.update(cx, |_, window, _| window.remove_window()).ok();
        }
        if !visible || !self.enabled {
            cx.notify();
            return;
        }
        let Some(bounds) = self.bounds.get() else { return };
        let date = parse_date(self.field.read(cx).text()).or(self.date).and_then(day_of);
        let pane = cx.new(|cx| CalendarPane::new(date, cx));
        let subscription =
            cx.subscribe_in(&pane, window, |this, _, event: &CalendarEvent, window, cx| this.calendar_event(event, window, cx));
        self._subscriptions.push(subscription);
        let year = date.unwrap_or_else(|| chrono::Local::now().date_naive()).year();
        let (width, height) = CalendarPane::preferred_size(year, window, cx);
        let size = gpui::size(px(width + 2. * POPUP_INSETS_X), px(height + 2. * POPUP_INSETS_Y));
        // `popup.show(peer, 0, peer.getHeight())`, in the screen.
        let origin = window.bounds().origin + bounds.bottom_left();
        let options = gpui::WindowOptions {
            window_bounds: Some(gpui::WindowBounds::Windowed(Bounds::new(origin, size))),
            titlebar: None,
            focus: true,
            kind: crate::popup_window::kind(window),
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            window_background: gpui::WindowBackgroundAppearance::Transparent,
            ..Default::default()
        };
        let picker = cx.entity().downgrade();
        let root = pane.clone();
        let owned = crate::popup_window::Owned::by(window);
        let task = cx.open_window(options, move |window, cx| {
            // `LafManagerImpl`: a heavyweight popup menu's window is rounded, with the popup's border.
            let border = crate::popup_window::default_border(cx);
            crate::popup_window::configure(window, crate::popup_window::PopupCornerType::RoundedWindow, Some(border), cx);
            // `calendarPane.requestFocus`: the grid takes the focus.
            let focus = root.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
            cx.new(|cx| {
                owned.hold_in(window, cx);
                // `MouseClickListener`: a press outside the popup's window hides it.
                cx.observe_window_activation(window, move |_, window, cx| {
                    if !window.is_window_active() {
                        picker.update(cx, |this, cx| this.popup_closed(cx)).ok();
                    }
                })
                .detach();
                CalendarPopup { pane: root }
            })
        });
        let handle: Rc<Cell<Option<WindowHandle<CalendarPopup>>>> = Rc::default();
        let opened = handle.clone();
        cx.spawn(async move |_, _| {
            if let Ok(window) = task.await {
                opened.set(Some(window));
            }
        })
        .detach();
        self.popup = Some(handle);
        cx.notify();
    }

    /// The popup's window went away on its own (a press elsewhere).
    fn popup_closed(&mut self, cx: &mut Context<Self>) {
        if let Some(popup) = self.popup.take().and_then(|popup| popup.take()) {
            cx.defer(move |cx| {
                popup.update(cx, |_, window, _| window.remove_window()).ok();
            });
        }
        cx.notify();
    }

    /// `ComponentListener`: what the calendar chose.
    fn calendar_event(&mut self, event: &CalendarEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            // `propertyChange` from the pane: the popup closes and the field takes the day, at the
            // field's time (`keepTime`), which its text holds as midnight; none empties it.
            CalendarEvent::Date(day) => {
                self.show_popup(false, window, cx);
                self.set_day(*day, cx);
            }
            // `commit`: the popup closes and the field takes the pane's date.
            CalendarEvent::Commit(day) => {
                self.show_popup(false, window, cx);
                if self.date.is_some() || day.is_some() {
                    self.set_day(*day, cx);
                }
            }
            CalendarEvent::Action | CalendarEvent::Revert => self.show_popup(false, window, cx),
        }
        // The focus goes back to the dialog's window, the field's.
        window.focus(&self.field.read(cx).focus_handle(cx), cx);
    }

    fn set_day(&mut self, day: Option<chrono::NaiveDate>, cx: &mut Context<Self>) {
        match day.and_then(midnight) {
            Some(date) => self.set_date(date, cx),
            None => {
                self.date = None;
                self.field.update(cx, |field, cx| field.set_text("", cx));
                cx.notify();
            }
        }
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
            self.revert(cx);
        }
    }

    fn revert(&mut self, cx: &mut Context<Self>) {
        let text = self.date.map(format_date).unwrap_or_default();
        self.field.update(cx, |field, cx| {
            field.set_text(&text, cx);
            field.move_to_end(cx);
        });
    }

    /// The width the picker is given, which its field takes but for the button (`BorderLayout`).
    pub fn lay_out(&mut self, width: f32) {
        self.width = Some(width);
    }

    /// The least width: the field's (`TextField.minimumSize`), and the button.
    pub fn minimum_width(window: &Window, cx: &App) -> f32 {
        let field = crate::ActiveTheme::theme(cx).size("TextField.minimumSize", crate::Size::new(49, 24)).width;
        f32::from(field) + Button::width("", window, cx)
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

/// A raster icon as gpui draws it at `scale`: scaled up to the device pixels by repeating
/// pixels, as Java2D scales an `ImageIcon` on a Retina screen (nearest neighbor, where gpui would
/// interpolate), and in gpui's BGRA order.
pub(crate) fn raster_image(pixels: &image::RgbaImage, scale: f32) -> Arc<RenderImage> {
    let factor = (scale.round() as u32).max(1);
    let mut scaled =
        image::imageops::resize(pixels, pixels.width() * factor, pixels.height() * factor, image::imageops::FilterType::Nearest);
    for pixel in scaled.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Arc::new(RenderImage::new(vec![image::Frame::new(scaled)]))
}

/// The picker's icon, and its disabled look through the theme's gray filter
/// (`LookAndFeel.getDisabledIcon`), as images for gpui at `scale`.
fn picker_images(scale: f32, cx: &App) -> Option<(Arc<RenderImage>, Arc<RenderImage>)> {
    let filter = crate::ActiveTheme::theme(cx).gray_filter();
    let decoded = image::load_from_memory_with_format(PICKER_ICON, image::ImageFormat::Png).ok()?.to_rgba8();
    let to_render = |pixels: image::RgbaImage| raster_image(&pixels, scale);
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
        let field_width = self.width.map_or(field_width, |width| width - button_width);
        let scale = window.scale_factor();
        let images = window
            .use_keyed_state(gpui::ElementId::Name(format!("date-picker-images-{scale}").into()), cx, |_, cx| picker_images(scale, cx))
            .read(cx)
            .clone();
        let image = images.map(|(enabled, disabled)| if self.enabled { enabled } else { disabled });
        let bounds = self.bounds.clone();
        div()
            .relative()
            .flex()
            .flex_none()
            .child(canvas(move |area, _, _| bounds.set(Some(area)), |_, _, _, _| {}).absolute().size_full())
            // `installKeyboardActions`: Alt+C shows the calendar. Its Page Down never gets to the
            // picker: the field's own binding (`aqua-page-down`, `WHEN_FOCUSED`) comes first.
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let keys = &event.keystroke;
                if keys.key == "c" && keys.modifiers.alt && !keys.modifiers.platform && !keys.modifiers.control {
                    this.show_popup(true, window, cx);
                    cx.stop_propagation();
                }
            }))
            // `JFormattedTextField.CommitAction`: Enter commits an edited text and stops there;
            // else it goes on to the dialog's default button.
            .capture_action(cx.listener(|this, _: &crate::dialog::ConfirmDialog, window, cx| {
                if this.field.read(cx).is_focused(window) && this.edited(cx) {
                    this.commit(cx);
                    cx.stop_propagation();
                }
            }))
            // `JFormattedTextField.CancelAction`.
            .capture_action(cx.listener(|this, _: &crate::dialog::CancelDialog, window, cx| {
                if ESCAPE_REVERTS && this.field.read(cx).is_focused(window) && this.edited(cx) {
                    this.revert(cx);
                    cx.stop_propagation();
                }
            }))
            .child(BorderedField::new(self.field.clone(), field_width).enabled(self.enabled))
            .child(
                crate::popup_window::opens_popup(div().flex_none()).child(
                    Button::new("date-picker-button", "")
                        .image(image)
                        .focusable(false)
                        .enabled(self.enabled)
                        .min_width(button_width)
                        // `actionPerformed` for the button: shows the calendar, or with it showing
                        // `commitOrRevert`, which reverts the popup's pane and hides it.
                        .on_click(cx.listener(|this, _, window, cx| {
                            let visible = this.popup.is_none();
                            this.show_popup(visible, window, cx);
                        })),
                ),
            )
    }
}

use gpui::prelude::FluentBuilder as _;
