// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/IdeStatusBarImpl.kt (registerFocusableWidget, its traversal policy)
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/WidgetEffectRenderer.kt (paintFocusBorder)
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/StatusBarUtil.kt (performPrimaryAction)

//! The status bar with the keyboard: Focus Status Bar goes to its first widget, Tab and the arrows go through them, Space and Enter do
//! what a click does, and Escape goes back.

use std::rc::Rc;

use gpui::{AnyElement, App, Context, FocusHandle, IntoElement as _, KeyDownEvent, Styled as _, Window, canvas, px};
use jolt_ui::focus_order::FocusOrder;
use jolt_ui::{ActiveTheme as _, Insets, darcula, java2d};

use super::{StatusBar, StatusBarEvent};

/// The arc of the ring around the widget with the focus (`WidgetEffectRenderer.paintFocusBorder`).
const RING_ARC: f32 = 10.;
/// How far the ring reaches past the hover background (`getFocusBorderBounds`).
const RING_GAP: f32 = 1.;

/// Something in the status bar that takes the focus.
#[derive(Clone)]
pub(crate) struct Stop {
    pub focus: FocusHandle,
    pub is_enabled: bool,
    /// What a click on it does.
    pub press: Rc<dyn Fn(&mut Window, &mut App)>,
}

impl StatusBar {
    /// `focusFirstWidget`, unless the focus is in the status bar already.
    pub fn focus_first(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.scope.contains_focused(window, cx) {
            return;
        }
        if let Some(first) = self.stops.iter().find(|stop| stop.is_enabled) {
            self.came_from = window.focused(cx);
            window.focus(&first.focus.clone(), cx);
            cx.notify();
        }
    }

    /// What takes the focus now. A widget that has it and went away passes it on to the next one (`focusNextWidgetAfter`,
    /// `Component.hide`).
    pub(super) fn set_stops(&mut self, stops: Vec<Stop>, window: &mut Window, cx: &mut Context<Self>) {
        let takes = |stop: &Stop| stops.iter().any(|now| now.focus == stop.focus && now.is_enabled);
        if let Some(gone) = self.stops.iter().position(|stop| stop.focus.is_focused(window)).filter(|&at| !takes(&self.stops[at])) {
            let (before, after) = self.stops.split_at(gone);
            let next = after.iter().chain(before).find(|stop| takes(stop)).map(|stop| stop.focus.clone());
            cx.defer_in(window, move |this, window, cx| match next {
                Some(next) => {
                    window.focus(&next, cx);
                    cx.notify();
                }
                None => this.leave(window, cx),
            });
        }
        self.stops = stops;
    }

    /// `restoreFocusToPreviousComponent`.
    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        match self.came_from.take() {
            Some(came_from) => window.focus(&came_from, cx),
            None => cx.emit(StatusBarEvent::FocusEditor),
        }
    }

    pub(super) fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(focused) = self.stops.iter().find(|stop| stop.focus.is_focused(window)) else { return };
        let modifiers = event.keystroke.modifiers;
        if modifiers.control || modifiers.alt || modifiers.platform || modifiers.function {
            return;
        }
        let forward = match event.keystroke.key.as_str() {
            "tab" => Some(!modifiers.shift),
            "right" if !modifiers.shift => Some(true),
            "left" if !modifiers.shift => Some(false),
            _ => None,
        };
        if let Some(forward) = forward {
            let order = FocusOrder::default();
            self.stops.iter().fold(order, |order, stop| order.then(stop.focus.clone(), stop.is_enabled)).go(forward, window, cx);
            cx.notify();
        } else {
            match event.keystroke.key.as_str() {
                _ if modifiers.shift => return,
                "space" | "enter" if focused.is_enabled => {
                    let press = focused.press.clone();
                    // It may ask the status bar where its widget is.
                    window.defer(cx, move |window, cx| press(window, cx));
                }
                "escape" => self.leave(window, cx),
                _ => return,
            }
        }
        cx.stop_propagation();
    }
}

/// The ring of what has the focus (`paintFocusBorder`), in an element whose hover background is `insets` from its edges.
pub(crate) fn focus_ring(focus: &FocusHandle, insets: Insets, window: &Window, cx: &App) -> Option<AnyElement> {
    if !jolt_ui::popup_window::has_focus(focus, window) {
        return None;
    }
    let color = cx.theme().color_or("Component.focusColor", 0x3871E1);
    let paint = move |bounds: gpui::Bounds<gpui::Pixels>, _: (), window: &mut Window, cx: &mut App| {
        let area = bounds.map(f32::from);
        let ring = darcula::rounded_ring(area.origin.x, area.origin.y, area.size.width, area.size.height, RING_ARC, darcula::BW);
        java2d::fill_even_odd(&ring, color, bounds, window, cx);
    };
    let edge = |inset: i32| px(inset as f32 - RING_GAP);
    let ring = canvas(|_, _, _| {}, paint).absolute();
    Some(ring.top(edge(insets.top)).left(edge(insets.left)).bottom(edge(insets.bottom)).right(edge(insets.right)).into_any_element())
}
