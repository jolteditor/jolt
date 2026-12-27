// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/components/OnOffButton.java
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaOnOffButtonUI.kt

//! An on/off switch (`DarculaOnOffButtonUI`): a track with a notch at its on or off end, drawn from
//! the `toggle*.svg` icons in the theme's colors. Tab reaches it, a press focuses it, and a click or Space turns it; it looks
//! the same under the mouse and pressed. [`OnOffButton::shown`] only shows a state, as a list's row does.

use std::rc::Rc;

use gpui::{
    App, ElementId, FocusHandle, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, RenderOnce,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};

/// The size of every `toggle*.svg`, the focus ring's room around the track included.
pub const WIDTH: f32 = 32.;
pub const HEIGHT: f32 = 22.;

/// `DarculaOnOffButtonUI.getIcon`: a disabled switch has no focused look.
fn icon_path(on: bool, enabled: bool, focused: bool) -> String {
    let base = if on { "toggleOn" } else { "toggleOff" };
    let state = match (enabled, focused) {
        (false, _) => "Disabled",
        (true, true) => "Focused",
        (true, false) => "",
    };
    format!("{base}{state}.svg")
}

type ToggleHandler = Rc<dyn Fn(bool, &mut Window, &mut App) + 'static>;

#[derive(IntoElement)]
pub struct OnOffButton {
    /// None for one that only shows a state.
    id: Option<ElementId>,
    on: bool,
    enabled: bool,
    focused: bool,
    /// The focus handle its owner focuses, if it has one; else the switch keeps one of its own.
    focus: Option<FocusHandle>,
    on_toggle: Option<ToggleHandler>,
}

impl OnOffButton {
    pub fn new(id: impl Into<ElementId>, on: bool) -> Self {
        Self { id: Some(id.into()), ..Self::shown(on) }
    }

    /// The look of a switch, which neither the mouse nor the keyboard reaches (a cell renderer's).
    pub fn shown(on: bool) -> Self {
        Self { id: None, on, enabled: true, focused: false, focus: None, on_toggle: None }
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Shows the focused look whether or not the switch has the focus.
    pub fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }

    /// Takes the focus through `handle`, which its owner can focus (`requestFocus`).
    pub fn focus_handle(mut self, handle: FocusHandle) -> Self {
        self.focus = Some(handle);
        self
    }

    /// Hears what the user turns it to.
    pub fn on_toggle(mut self, handler: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_toggle = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for OnOffButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = |focused: bool| crate::icon(icon_path(self.on, self.enabled, focused)).area(px(WIDTH), px(HEIGHT));
        let Some(id) = self.id else {
            return look(self.focused).into_any_element();
        };
        // A `JToggleButton` takes the focus as a button does; Swing has no focus owner in an inactive window.
        let focus = crate::button::take_focus(&id, self.focus, self.enabled, window, cx);
        let has_focus = focus.as_ref().is_some_and(|focus| focus.is_focused(window)) && window.is_window_active();
        let switch = div().id(id).flex_none().w(px(WIDTH)).h(px(HEIGHT)).child(look(self.focused || has_focus));
        let mut switch = match focus {
            Some(focus) => crate::button::takes_arrows(crate::button::with_focus(switch, focus, None)),
            None => switch.on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default()),
        };
        if self.enabled
            && let Some(handler) = self.on_toggle
        {
            let on = self.on;
            switch = switch.on_click(move |_, window, cx| handler(!on, window, cx));
        }
        switch.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_state_has_an_icon() {
        for on in [false, true] {
            for (enabled, focused) in [(true, false), (true, true), (false, false), (false, true)] {
                let path = icon_path(on, enabled, focused);
                assert!(jolt_icons::load(&path, true).is_some(), "missing {path}");
            }
        }
        assert_eq!(icon_path(true, false, true), "toggleOnDisabled.svg");
    }

    struct Switches {
        on: [bool; 2],
    }

    impl gpui::Render for Switches {
        fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
            let this = cx.weak_entity();
            div().flex().children([true, false].into_iter().enumerate().map(|(index, enabled)| {
                let this = this.clone();
                OnOffButton::new(("switch", index), self.on[index]).enabled(enabled).on_toggle(move |on, _, cx| {
                    let _ = this.update(cx, |this, cx| {
                        this.on[index] = on;
                        cx.notify();
                    });
                })
            }))
        }
    }

    #[gpui::test]
    fn a_click_and_space_turn_it(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (switches, mut cx) = cx.add_window_view(|_, _| Switches { on: [false; 2] });
        let cx = &mut cx;
        let click = |cx: &mut gpui::VisualTestContext, x: f32| {
            cx.simulate_click(gpui::point(px(x), px(HEIGHT / 2.)), gpui::Modifiers::default());
        };
        click(cx, WIDTH / 2.);
        assert!(switches.read_with(cx, |this, _| this.on[0]), "a click turns it on");
        let press = |cx: &mut gpui::VisualTestContext, key: &'static str| {
            cx.simulate_keystrokes(key);
            cx.simulate_event(gpui::KeyUpEvent { keystroke: gpui::Keystroke::parse(key).expect("a key") });
        };
        press(cx, "space");
        assert!(!switches.read_with(cx, |this, _| this.on[0]), "the click focused it, so Space turns it off");
        press(cx, "enter");
        assert!(!switches.read_with(cx, |this, _| this.on[0]), "Enter is the dialog's");
        click(cx, WIDTH * 1.5);
        assert!(!switches.read_with(cx, |this, _| this.on[1]), "a disabled one stays as it is");
    }
}
