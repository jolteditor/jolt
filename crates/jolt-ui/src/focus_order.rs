// Copyright 2000-2023 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-api/src/com/intellij/ui/ListFocusTraversalPolicy.java.

//! The order that Tab goes in, where a component lists it instead of leaving it to the layout.

use gpui::{App, FocusHandle, Window};

/// The components in their order, each with whether it takes the focus: whether it shows and is enabled.
#[derive(Default)]
pub struct FocusOrder(Vec<(FocusHandle, bool)>);

impl FocusOrder {
    pub fn then(mut self, component: FocusHandle, takes: bool) -> Self {
        self.0.push((component, takes));
        self
    }

    /// Tab, or Shift Tab: on to the next one that takes the focus, round to the other end. From a component that isn't in the
    /// order, to the first one (`getDefaultComponent`).
    pub fn go(&self, forward: bool, window: &mut Window, cx: &mut App) {
        let count = self.0.len();
        let at = self.0.iter().position(|(component, _)| component.is_focused(window));
        let mut following = (0..count).map(|step| match at {
            None => step,
            Some(at) if forward => (at + step + 1) % count,
            Some(at) => (at + count - step - 1) % count,
        });
        if let Some(next) = following.find(|&next| self.0[next].1) {
            window.focus(&self.0[next].0, cx);
        }
    }

    /// Goes on from a component that has the focus and no longer takes it (`Component.disable`, `Component.hide`).
    pub fn leave_disabled(&self, window: &mut Window, cx: &mut App) {
        if self.0.iter().any(|(component, takes)| !takes && component.is_focused(window)) {
            self.go(true, window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[gpui::test]
    fn tab_goes_round_what_takes_the_focus(cx: &mut TestAppContext) {
        let mut cx = cx.add_empty_window();
        cx.update(|window, cx| {
            let components: [FocusHandle; 4] = std::array::from_fn(|_| cx.focus_handle());
            let order = |takes: [bool; 4]| {
                components.iter().zip(takes).fold(FocusOrder::default(), |order, (component, takes)| order.then(component.clone(), takes))
            };
            let focused = |window: &Window| components.iter().position(|component| component.is_focused(window));
            let some = order([true, false, true, true]);
            for expected in [0, 2, 3, 0] {
                some.go(true, window, cx);
                assert_eq!(focused(window), Some(expected));
            }
            for expected in [3, 2, 0] {
                some.go(false, window, cx);
                assert_eq!(focused(window), Some(expected));
            }
            some.leave_disabled(window, cx);
            assert_eq!(focused(window), Some(0));
            order([false, false, true, true]).leave_disabled(window, cx);
            assert_eq!(focused(window), Some(2));
            // The only one keeps it.
            order([false, false, true, false]).go(true, window, cx);
            assert_eq!(focused(window), Some(2));
            // From elsewhere, to the first.
            window.focus(&cx.focus_handle(), cx);
            some.go(false, window, cx);
            assert_eq!(focused(window), Some(0));
        });
    }
}
