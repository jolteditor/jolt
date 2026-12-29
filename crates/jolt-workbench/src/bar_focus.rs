// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/headertoolbar/MainToolbarFocusSupport.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/IdeStatusBarImpl.kt (registerFocusableWidget, its traversal policy)
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/StatusBarUtil.kt (performPrimaryAction)

//! The main toolbar and the status bar with the keyboard: an action goes to a bar's first component, Tab and the arrows go through them,
//! Space and Enter do what a click does, and Escape goes back. Tab never comes in from outside.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{App, Context, FocusHandle, KeyDownEvent, SharedString, Window};
use jolt_ui::focus_order::FocusOrder;

/// What a key does to a component, as a click on it.
pub(crate) type Press = Rc<dyn Fn(&mut Window, &mut App)>;

/// A component of the bar that takes the focus.
#[derive(Clone)]
pub(crate) struct Stop {
    pub focus: FocusHandle,
    pub is_enabled: bool,
    /// None where the component has keys of its own.
    pub press: Option<Press>,
    /// Down presses it too: it has an arrow for its popup (`shallPaintDownArrow`).
    pub has_arrow: bool,
}

/// Which component gets the focus as the one that has it goes away or is disabled.
#[derive(Clone, Copy)]
pub(crate) enum PassesTo {
    /// The one after it, round to the first (`focusNextWidgetAfter`, `Component.hide`).
    Next,
    /// The one in its place, else the nearest before it, else after it (`findSameIndexOrFallbackFocusableItem`).
    SamePlace,
}

/// The focus leaves the bar, with nothing to go back to (`activateEditorComponent`).
pub(crate) struct FocusEditor;

pub(crate) struct BarFocus {
    /// Whether the focus is in the bar.
    scope: FocusHandle,
    handles: RefCell<HashMap<SharedString, FocusHandle>>,
    stops: Vec<Stop>,
    /// What had the focus before (`restoreFocusTargetRef`).
    came_from: Option<FocusHandle>,
    passes_to: PassesTo,
}

impl gpui::EventEmitter<FocusEditor> for BarFocus {}

impl BarFocus {
    pub fn new(passes_to: PassesTo, cx: &mut Context<Self>) -> Self {
        Self { scope: cx.focus_handle(), handles: Default::default(), stops: Vec::new(), came_from: None, passes_to }
    }

    /// The bar's own, for the element with all its components.
    pub fn scope(&self) -> &FocusHandle {
        &self.scope
    }

    /// The focus of the component called `id`.
    pub fn handle(&self, id: impl Into<SharedString>, cx: &App) -> FocusHandle {
        self.handles.borrow_mut().entry(id.into()).or_insert_with(|| cx.focus_handle()).clone()
    }

    /// Goes to the first component, unless the focus is in the bar already (`focusFirstItem`, `focusFirstWidget`).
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

    /// What takes the focus now, in the order of Tab.
    pub fn set_stops(&mut self, stops: Vec<Stop>, window: &mut Window, cx: &mut Context<Self>) {
        let takes = |stop: &Stop| stops.iter().any(|now| now.focus == stop.focus && now.is_enabled);
        if let Some(gone) = self.stops.iter().position(|stop| stop.focus.is_focused(window)).filter(|&at| !takes(&self.stops[at])) {
            let next = match self.passes_to {
                PassesTo::Next => {
                    let (before, after) = self.stops.split_at(gone);
                    after.iter().chain(before).find(|stop| takes(stop))
                }
                PassesTo::SamePlace => {
                    let (before, from) = stops.split_at(gone.min(stops.len()));
                    let mut near = from.first().into_iter().chain(before.iter().rev()).chain(from.iter().skip(1));
                    near.find(|stop| stop.is_enabled)
                }
            };
            let next = next.map(|stop| stop.focus.clone());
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
            None => cx.emit(FocusEditor),
        }
    }

    pub fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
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
                key @ ("space" | "enter" | "down") if focused.is_enabled && (key != "down" || focused.has_arrow) => {
                    let Some(press) = focused.press.clone() else { return };
                    // It may ask the bar where its component is.
                    window.defer(cx, move |window, cx| press(window, cx));
                }
                "escape" => self.leave(window, cx),
                _ => return,
            }
        }
        cx.stop_propagation();
    }
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext as _, TestAppContext};

    use super::*;

    /// The component that gets the focus as `disabled` of five that has it is disabled, or goes away with `is_gone`.
    fn passed(passes_to: PassesTo, disabled: [bool; 5], had: usize, is_gone: bool, cx: &mut TestAppContext) -> Option<usize> {
        const IDS: [&str; 5] = ["a", "b", "c", "d", "e"];
        let bar = cx.new(|cx| BarFocus::new(passes_to, cx));
        let mut cx = cx.add_empty_window();
        cx.update(|window, cx| {
            bar.update(cx, |bar, cx| {
                let stops = |bar: &BarFocus, disabled: [bool; 5], cx: &App| -> Vec<Stop> {
                    let stop = |(id, disabled): (&'static str, bool)| Stop {
                        focus: bar.handle(id, cx),
                        is_enabled: !disabled,
                        press: None,
                        has_arrow: false,
                    };
                    IDS.into_iter().zip(disabled).map(stop).collect()
                };
                bar.set_stops(stops(bar, [false; 5], cx), window, cx);
                window.focus(&bar.handle(IDS[had], cx), cx);
                let mut now = stops(bar, disabled, cx);
                if is_gone {
                    now.remove(had);
                }
                bar.set_stops(now, window, cx);
            })
        });
        cx.run_until_parked();
        cx.update(|window, cx| IDS.iter().position(|id| bar.read(cx).handle(*id, cx).is_focused(window)))
    }

    #[gpui::test]
    fn a_component_that_goes_away_passes_the_focus_on(cx: &mut TestAppContext) {
        let only = |disabled: &[usize]| std::array::from_fn(|at| disabled.contains(&at));
        for (passes_to, disabled, had, is_gone, expected) in [
            (PassesTo::Next, only(&[2]), 2, false, Some(3)),
            (PassesTo::Next, only(&[4]), 4, false, Some(0)),
            (PassesTo::Next, only(&[]), 1, true, Some(2)),
            (PassesTo::SamePlace, only(&[2]), 2, false, Some(1)),
            (PassesTo::SamePlace, only(&[0, 1, 2]), 2, false, Some(3)),
            (PassesTo::SamePlace, only(&[]), 1, true, Some(2)),
            (PassesTo::SamePlace, only(&[]), 4, true, Some(3)),
            (PassesTo::SamePlace, only(&[1]), 3, false, Some(3)),
        ] {
            assert_eq!(passed(passes_to, disabled, had, is_gone, cx), expected, "{disabled:?}, {had}, {is_gone}");
        }
    }
}
