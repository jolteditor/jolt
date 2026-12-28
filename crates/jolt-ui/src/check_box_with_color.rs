// Copyright 2000-2019 JetBrains s.r.o. Use of this source code is governed by the Apache 2.0 license that can be found in the LICENSE file.
// Modified by the Jolt authors: ported to Rust from platform/platform-api/src/com/intellij/ui/CheckBoxWithColorChooser.java.

//! A check box with a color after it (`CheckBoxWithColorChooser`), which a click on the color changes while the box is checked.

use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, InteractiveElement as _, IntoElement, MouseDownEvent, MouseUpEvent,
    ParentElement as _, Render, SharedString, Styled as _, Window, div, px,
};
use jolt_theme::Color;

use crate::checkbox::CheckBox;
use crate::color_chooser::ColorChooserOptions;
use crate::hsla;
use crate::popup_menu::ActionTexts;
use crate::press::Click;

/// `MyColorButton.getPreferredSize`.
const SIZE: f32 = 12.;

/// The user checked or unchecked the box, or chose another color.
pub struct CheckBoxWithColorChanged;

pub struct CheckBoxWithColor {
    label: SharedString,
    checked: bool,
    color: Color,
    focus: FocusHandle,
    click: Click,
}

impl EventEmitter<CheckBoxWithColorChanged> for CheckBoxWithColor {}

impl Focusable for CheckBoxWithColor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl CheckBoxWithColor {
    /// White by itself, as `CheckBoxWithColorChooser(text)`.
    pub fn new(label: impl Into<SharedString>, checked: bool, color: Option<Color>, cx: &mut Context<Self>) -> Self {
        Self {
            label: label.into(),
            checked,
            color: color.unwrap_or(Color::WHITE),
            focus: cx.focus_handle().tab_stop(true),
            click: Click::default(),
        }
    }

    pub fn is_checked(&self) -> bool {
        self.checked
    }

    pub fn set_checked(&mut self, checked: bool, cx: &mut Context<Self>) {
        self.checked = checked;
        cx.notify();
    }

    pub fn color(&self) -> Color {
        self.color
    }

    pub fn set_color(&mut self, color: Color, cx: &mut Context<Self>) {
        self.color = color;
        cx.notify();
    }

    /// `MyColorButton`'s click.
    fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.checked {
            return;
        }
        let title = ActionTexts::message("messages.UIBundle", "dialog.title.choose.color", &[], cx);
        let this = cx.weak_entity();
        let chosen = move |color: Option<Color>, cx: &mut App| {
            let Some(color) = color else { return };
            this.update(cx, |this, cx| {
                this.set_color(color, cx);
                cx.emit(CheckBoxWithColorChanged);
            })
            .ok();
        };
        ColorChooserOptions::new(title.unwrap_or_else(|| "Choose color".into()), Some(self.color)).show(window, |_, _| {}, chosen, cx);
    }
}

impl Render for CheckBoxWithColor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        let check =
            CheckBox::new("check", self.label.clone(), self.checked).focus_handle(self.focus.clone()).on_toggle(move |on, _, cx| {
                this.update(cx, |this, cx| {
                    this.set_checked(on, cx);
                    cx.emit(CheckBoxWithColorChanged);
                })
                .ok();
            });
        // `BoxLayout`: the middles at the same point, each half rounded down.
        let top = (CheckBox::height(1, cx) / 2.).floor() - (SIZE / 2.).floor();
        // `MyColorButton`, which never takes the focus.
        let color = div()
            .mt(px(top))
            .id("color")
            .debug_selector(|| "color".into())
            .flex_none()
            .size(px(SIZE))
            .bg(hsla(self.color))
            .on_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, window, _| {
                window.prevent_default();
                this.click.press(event);
            }))
            .capture_any_mouse_up(cx.listener(|this, event: &MouseUpEvent, window, cx| {
                if this.click.release(event) {
                    this.choose(window, cx);
                }
            }));
        div().flex().flex_none().items_start().child(check).child(color)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialog::{DialogResult, DialogWrapper};
    use gpui::{Modifiers, TestAppContext, VisualTestContext};

    #[gpui::test]
    fn its_color_can_be_chosen_while_it_is_checked(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let color = Color::rgb(0x35, 0x74, 0xF0);
        let (check, mut cx) = cx.add_window_view(|_, cx| CheckBoxWithColor::new("Caret color", false, Some(color), cx));
        let cx = &mut cx;
        cx.run_until_parked_with_frame();
        let square = cx.debug_bounds("color").expect("its square").center();
        let dialog = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            cx.windows().into_iter().find_map(|window| window.downcast::<DialogWrapper>())
        };
        cx.simulate_click(square, Modifiers::default());
        assert!(dialog(cx).is_none());
        cx.update(|_, cx| check.update(cx, |check, cx| check.set_checked(true, cx)));
        cx.run_until_parked_with_frame();
        cx.simulate_click(square, Modifiers::default());
        let opened = dialog(cx).expect("the dialog");
        // The click on the square left the check box as it was.
        opened.update(cx, |dialog, window, cx| dialog.close(DialogResult::Button(1), window, cx)).expect("the dialog");
        cx.run_until_parked();
        assert!(dialog(cx).is_none());
        assert_eq!(cx.update(|_, cx| (check.read(cx).is_checked(), check.read(cx).color())), (true, color));
    }
}
