// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/JBIntSpinner.java
// - platform/platform-api/src/com/intellij/ui/PortField.java
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaSpinnerUI.java
// - platform/platform-impl/src/com/intellij/ui/dsl/builder/impl/RowImpl.kt (spinner)

//! A number spinner (`JBIntSpinner`, and `JSpinner` for numbers with a fraction): a text field with its number at the right,
//! and at its right end, set off by a line, the area with an up and a down triangle that step the number within its range.

use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, Bounds, Entity, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, PathBuilder, Pixels, RenderOnce,
    ScrollEvent, StatefulInteractiveElement as _, Styled as _, Task, Window, canvas, div, fill, point, px, size,
};

use crate::form::{BorderedField, FIELD_INSETS, field_height};
use crate::text_field::{HorizontalAlignment, TextField};
use crate::wheel::{SCROLL_AMOUNT, Wheel};
use crate::{ActiveTheme as _, FontMetrics};

/// `DarculaSpinnerUI.ARROW_WIDTH` and `ARROW_HEIGHT`.
const ARROW_WIDTH: f32 = 9.;
const ARROW_HEIGHT: f32 = 5.;
/// `editorMargins`, at the left and right, and at the top and bottom.
const EDITOR_MARGIN: f32 = 5.;
const EDITOR_TOP: i32 = 1;
/// The editor's text field's own margins above and below its line (`DarculaTextFieldUI.getDefaultMargins`).
const LINE_MARGIN: i32 = 2;
/// The fewest columns of a `JBIntSpinner`'s field.
const LEAST_COLUMNS: usize = 4;
/// `PortField`'s largest number.
pub const LAST_PORT: i64 = 65535;
/// `BasicSpinnerUI`: a held arrow steps again after the first, and then after each of the second.
const REPEAT_DELAY: Duration = Duration::from_millis(300);
const REPEAT_PERIOD: Duration = Duration::from_millis(60);

/// The numbers a spinner goes through.
#[derive(Clone, Copy)]
struct Numbers {
    min: f64,
    max: f64,
    step: f64,
    /// A `JBIntSpinner`'s, which also selects its text when it gets the focus and is turned by the wheel.
    whole: bool,
}

impl Numbers {
    fn parse(&self, text: &str) -> Option<f64> {
        let value = parse(text)?;
        let value = if self.whole { value.trunc() } else { value };
        (self.min..=self.max).contains(&value).then_some(value)
    }

    /// The next number, or none past the ends.
    fn next(&self, value: f64, steps: f64) -> Option<f64> {
        let next = rounded(value + steps * self.step);
        (self.min..=self.max).contains(&next).then_some(next)
    }
}

/// The number a text starts with (`DecimalFormat.parseObject`).
fn parse(text: &str) -> Option<f64> {
    let is_part = |(at, ch): &(usize, char)| ch.is_ascii_digit() || *ch == '.' || *ch == '-' && *at == 0;
    let end = text.char_indices().take_while(is_part).last().map_or(0, |(at, _)| at + 1);
    // A second point ends it.
    let end = text[..end].match_indices('.').nth(1).map_or(end, |(at, _)| at);
    text[..end].parse().ok()
}

fn rounded(value: f64) -> f64 {
    (value * 1000.).round() / 1000.
}

/// Escape takes back what was typed into a field with a value, before it closes the dialog (`FormattedTextField.focusInputMap`
/// of the runtime's own look and feel, which macOS's hasn't).
pub(crate) const ESCAPE_REVERTS: bool = !cfg!(target_os = "macos");

/// What a spinner keeps between frames.
#[derive(Default)]
struct State {
    /// The number to go back to from a text that is none (`JFormattedTextField.COMMIT_OR_REVERT`).
    value: Option<f64>,
    focused: bool,
    /// The field was pressed, and doesn't select its text for the focus it gets (`JBIntSpinner.mySelect`).
    pressed: bool,
    /// The arrow that is held, 1 or -1, and what steps again while the mouse is over it.
    held: Option<f64>,
    repeat: Option<Task<()>>,
    wheel: Wheel,
}

#[derive(IntoElement)]
pub struct Spinner {
    field: Entity<TextField>,
    numbers: Numbers,
    enabled: bool,
}

impl Spinner {
    pub fn new(field: Entity<TextField>, min: i64, max: i64) -> Self {
        Self { field, numbers: Numbers { min: min as f64, max: max as f64, step: 1., whole: true }, enabled: true }
    }

    /// Of a port (`PortField`), as wide as [`Self::width`] says for [`LAST_PORT`]. 0 is none, where `min` lets it be.
    pub fn port(field: Entity<TextField>, min: i64) -> Self {
        Self::new(field, min, LAST_PORT)
    }

    /// Of numbers with a fraction.
    pub fn decimal(field: Entity<TextField>, min: f64, max: f64, step: f64) -> Self {
        Self { field, numbers: Numbers { min, max, step, whole: false }, enabled: true }
    }

    /// How far a click on an arrow goes, 1 unless it is set.
    pub fn step(mut self, step: i64) -> Self {
        self.numbers.step = step as f64;
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// The number in a spinner's field, if it is one from `min` to `max`.
    pub fn value(field: &Entity<TextField>, min: f64, max: f64, cx: &App) -> Option<f64> {
        parse(field.read(cx).text()).filter(|value| (min..=max).contains(value))
    }

    /// A number as it is shown (`DecimalFormat`'s three digits at most).
    pub fn text(value: f64) -> String {
        rounded(value).to_string()
    }

    /// The arrow buttons' width: `Component.arrowAreaWidth` and the right inset.
    pub fn arrows_width(cx: &App) -> f32 {
        cx.theme().int("Component.arrowAreaWidth", 23) as f32 + FIELD_INSETS
    }

    /// The preferred width (`getSizeWithButtons`): the insets, the editor's margins, its columns of "m" for the largest
    /// number, and the arrow buttons.
    pub fn width(max: i64, window: &Window, cx: &App) -> f32 {
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let m = f32::from(crate::text_metrics::java_string_width("m", &font, theme.ui_font_size, window));
        let columns = max.to_string().len().max(LEAST_COLUMNS) as f32;
        FIELD_INSETS + EDITOR_MARGIN + columns * m + EDITOR_MARGIN + Self::arrows_width(cx)
    }
}

fn show(field: &Entity<TextField>, value: f64, cx: &mut App) {
    field.update(cx, |field, cx| field.show_text(&Spinner::text(value), cx));
}

/// `ArrowButtonHandler.actionPerformed`: from a text that is no number, no step.
fn step(field: &Entity<TextField>, numbers: Numbers, steps: f64, cx: &mut App) {
    let value = numbers.parse(field.read(cx).text());
    if let Some(next) = value.and_then(|value| numbers.next(value, steps)) {
        show(field, next, cx);
    }
}

/// Steps again and again while an arrow is held.
fn repeat(state: &Entity<State>, field: &Entity<TextField>, numbers: Numbers, steps: f64, cx: &mut App) {
    let field = field.clone();
    let task = cx.spawn(async move |cx| {
        cx.background_executor().timer(REPEAT_DELAY).await;
        loop {
            cx.update(|cx| step(&field, numbers, steps, cx));
            cx.background_executor().timer(REPEAT_PERIOD).await;
        }
    });
    state.update(cx, |state, _| (state.held, state.repeat) = (Some(steps), Some(task)));
}

impl RenderOnce for Spinner {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (field, numbers, enabled) = (self.field, self.numbers, self.enabled);
        let id = ("spinner", field.entity_id().as_u64());
        let state = window.use_keyed_state(id, cx, |_, _| State::default());
        let focused = field.read(cx).has_focus(window);
        let (value, edited) = (numbers.parse(field.read(cx).text()), field.read(cx).was_edited());
        let (was_focused, pressed, last) = state.update(cx, |state, _| {
            let before = (state.focused, state.pressed, state.value);
            if !focused || !edited {
                state.value = value.or(state.value);
            }
            if !focused {
                state.pressed = false;
            }
            state.focused = focused;
            before
        });
        if focused && !was_focused && !pressed && numbers.whole {
            let field = field.clone();
            window.defer(cx, move |_, cx| field.update(cx, |field, cx| field.select_all(cx)));
        }
        if was_focused
            && !focused
            && let Some(value) = value.or(last)
            && field.read(cx).text() != Self::text(value)
        {
            let field = field.clone();
            window.defer(cx, move |_, cx| show(&field, value, cx));
        }

        // The arrow buttons (`layout`): the upper one from 1 pixel down to the middle, the lower one from there.
        let width = Self::width(numbers.max as i64, window, cx);
        let arrows = Self::arrows_width(cx);
        let x = width - arrows;
        let half = (field_height(cx) / 2.).floor();
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        // `layout`: the editor is in the middle of what the margins leave of the field, rounded down the page.
        let line = metrics.ascent + metrics.descent;
        let left_over = (field_height(cx) - 2. * FIELD_INSETS) as i32 - 2 * EDITOR_TOP - (line + 2 * LINE_MARGIN);
        let baseline = EDITOR_TOP + (left_over + 1).div_euclid(2) + LINE_MARGIN + metrics.ascent;
        field.update(cx, |field, cx| {
            field.set_enabled(enabled, cx);
            field.set_alignment(HorizontalAlignment::Right);
            field.set_baseline(Some(baseline));
        });
        let arrow = |id: &'static str, top: f32, height: f32, steps: f64| {
            let (field, held, released, away) = (field.clone(), state.clone(), state.clone(), state.clone());
            let hovered_field = field.clone();
            let release = move |cx: &mut App| released.update(cx, |state, _| (state.held, state.repeat) = (None, None));
            let release_out = release.clone();
            div()
                .id(id)
                .absolute()
                .left(px(x))
                .top(px(top))
                .w(px(arrows))
                .h(px(height))
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    step(&field, numbers, steps, cx);
                    repeat(&held, &field, numbers, steps, cx);
                    TextField::focus(&field, window, cx);
                    cx.stop_propagation();
                    window.prevent_default();
                })
                .on_mouse_up(MouseButton::Left, move |_, _, cx| release(cx))
                .on_mouse_up_out(MouseButton::Left, move |_, _, cx| release_out(cx))
                .on_hover(move |hovered, _, cx| {
                    if away.read(cx).held != Some(steps) {
                        return;
                    }
                    if *hovered {
                        repeat(&away, &hovered_field, numbers, steps, cx);
                    } else {
                        away.update(cx, |state, _| state.repeat = None);
                    }
                })
        };
        let (wheel, wheel_field) = (state.clone(), field.clone());
        let on_wheel = move |event: &ScrollEvent, window: &mut Window, cx: &mut App| {
            cx.stop_propagation();
            let units = wheel.update(cx, |state, _| state.wheel.turn(&event.delta)) * SCROLL_AMOUNT;
            let value = numbers.parse(wheel_field.read(cx).text());
            // `calculateNewValue`.
            if let Some(value) = value.filter(|_| units != 0 && enabled && wheel_field.read(cx).has_focus(window)) {
                show(&wheel_field, (value + f64::from(units)).clamp(numbers.min, numbers.max), cx);
            }
        };
        let (key_field, enter_field, escape_field, escape_state) = (field.clone(), field.clone(), field.clone(), state.clone());
        let arrow_buttons = [arrow("spinner-up", 1., half, 1.), arrow("spinner-down", half, field_height(cx) - half, -1.)];
        div()
            .id(id)
            .relative()
            .flex_none()
            .w(px(width))
            .h(px(field_height(cx)))
            // `JFormattedTextField.CommitAction`: Enter commits an edited text and stops there, and else goes on to the dialog's
            // default button.
            .capture_action(move |_: &crate::dialog::ConfirmDialog, window, cx| {
                let field = enter_field.read(cx);
                if !field.is_focused(window) || !field.was_edited() {
                    return;
                }
                let value = numbers.parse(field.text());
                cx.stop_propagation();
                if let Some(value) = value {
                    show(&enter_field, value, cx);
                }
            })
            // `JFormattedTextField.CancelAction`.
            .when(ESCAPE_REVERTS, |spinner| {
                spinner.capture_action(move |_: &crate::dialog::CancelDialog, window, cx| {
                    let field = escape_field.read(cx);
                    if let Some(value) = escape_state.read(cx).value.filter(|_| field.is_focused(window) && field.was_edited()) {
                        show(&escape_field, value, cx);
                        cx.stop_propagation();
                    }
                })
            })
            // `Spinner.ancestorInputMap`: on macOS the text field takes these keys itself.
            .when(!cfg!(target_os = "macos") && enabled, |spinner| {
                spinner.on_key_down(move |event, _, cx| {
                    let steps = match event.keystroke.key.as_str() {
                        "up" => 1.,
                        "down" => -1.,
                        _ => return,
                    };
                    if !event.keystroke.modifiers.modified() {
                        step(&key_field, numbers, steps, cx);
                        cx.stop_propagation();
                    }
                })
            })
            .when(numbers.whole, |spinner| spinner.on_scroll(on_wheel))
            // The editor: its margins inside the insets, ending before the arrows.
            .child(
                div().capture_any_mouse_down(move |_, _, cx| state.update(cx, |state, _| state.pressed = true)).child(
                    BorderedField::new(field, width).text_insets(FIELD_INSETS + EDITOR_MARGIN, arrows + EDITOR_MARGIN).enabled(enabled),
                ),
            )
            .child(paint_arrows(x, arrows, enabled, cx))
            .when(enabled, |spinner| spinner.children(arrow_buttons.map(|button| button.block_mouse_except_scroll())))
    }
}

/// Each button's side line and its triangle (`paintTriangle`). The area's background (`ComboBox.ArrowButton.background`) is
/// the field's in the New UI themes, and isn't painted.
fn paint_arrows(x: f32, arrows: f32, enabled: bool, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let (outline, arrow) = if enabled {
        (theme.color_or("Component.borderColor", 0x40434A), theme.color_or("ComboBox.ArrowButton.iconColor", 0x6F737A))
    } else {
        let arrow = theme.color_or("ComboBox.ArrowButton.disabledIconColor", 0x5A5D63);
        (theme.color_or("Component.disabledBorderColor", 0x393B40), arrow)
    };
    let height = field_height(cx);
    let paint = move |bounds: Bounds<Pixels>, window: &mut Window| {
        let origin = bounds.origin;
        let (bw, lw) = (2., 1.);
        let half = (height / 2.).floor();
        // From the border's inside at the top to its inside at the bottom.
        let top = 1. + bw + lw;
        let bottom = half + (height - half - 1.) - (bw + lw);
        window.paint_quad(fill(Bounds::new(point(origin.x + px(x), origin.y + px(top)), size(px(lw), px(bottom - top))), outline));
        let arrow_x = ((arrows - FIELD_INSETS - ARROW_WIDTH) / 2.).floor();
        let mut triangle = |base_y: f32, apex_y: f32| {
            let mut path = PathBuilder::fill();
            path.move_to(point(origin.x + px(x + arrow_x), origin.y + px(base_y)));
            path.line_to(point(origin.x + px(x + arrow_x + ARROW_WIDTH), origin.y + px(base_y)));
            path.line_to(point(origin.x + px(x + arrow_x + ARROW_WIDTH / 2.), origin.y + px(apex_y)));
            path.close();
            if let Ok(path) = path.build() {
                window.paint_path(path, arrow);
            }
        };
        // The upper triangle's base 2 pixels above its button's bottom, the lower one's 2 below its top.
        let up_base = 1. + half - 2.;
        triangle(up_base, up_base - ARROW_HEIGHT);
        let down_base = half + 2.;
        triangle(down_base, down_base + ARROW_HEIGHT);
    };
    canvas(|_, _, _| {}, move |bounds, _, window, _| paint(bounds, window)).absolute().top_0().left_0().size_full()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AppContext as _;

    #[test]
    fn numbers_are_read_and_stepped() {
        assert_eq!(
            ["5", "5abc", "0.25", "1.2.3", "x", "", "-3", "2-1"].map(parse),
            [Some(5.), Some(5.), Some(0.25), Some(1.2), None, None, Some(-3.), Some(2.)]
        );
        let whole = Numbers { min: 1., max: 50., step: 1., whole: true };
        assert_eq!((whole.parse("7.9"), whole.parse("51"), whole.next(50., 1.), whole.next(2., -1.)), (Some(7.), None, None, Some(1.)));
        let parts = Numbers { min: 0., max: 1., step: 0.05, whole: false };
        assert_eq!((parts.next(0.1, 1.), parts.next(0.95, 1.), parts.next(0., -1.)), (Some(0.15), Some(1.), None));
        assert_eq!([0.1, 0.15, 1., 0.30000000000000004].map(Spinner::text), ["0.1", "0.15", "1", "0.3"]);
    }

    #[gpui::test]
    fn enter_commits_before_it_confirms(cx: &mut gpui::TestAppContext) {
        let field = cx.new(TextField::new);
        let shown = field.clone();
        let (host, mut cx) = crate::button::tests::shown(move |_, _| Spinner::new(shown.clone(), 1, 50).into_any_element(), cx);
        let cx = &mut cx;
        let state = |cx: &gpui::VisualTestContext| {
            (field.read_with(cx, |field, _| field.text().to_owned()), host.read_with(cx, |host, _| host.done))
        };
        cx.update(|window, cx| {
            field.update(cx, |field, cx| field.set_text("4", cx));
            TextField::focus(&field, window, cx);
        });
        cx.run_until_parked();
        field.update(cx, |field, cx| field.select_all(cx));
        cx.simulate_input("012");
        cx.simulate_keystrokes("enter");
        assert_eq!(state(cx), ("12".to_owned(), ""));
        cx.simulate_keystrokes("enter");
        assert_eq!(state(cx), ("12".to_owned(), "OK"));
        cx.simulate_input("3");
        cx.simulate_keystrokes("escape");
        assert_eq!(state(cx), if ESCAPE_REVERTS { ("12".to_owned(), "OK") } else { ("312".to_owned(), "Cancel") });
        cx.simulate_keystrokes("escape");
        assert_eq!(state(cx).1, "Cancel");
    }
}
