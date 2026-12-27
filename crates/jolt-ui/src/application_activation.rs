// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/ide/ApplicationActivationStateManager.kt.

//! Whether the application has the focus: one of its windows does. Opening a dialog or a popup deactivates a window, but not
//! the application, which saves and reads files again when that changes.

use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui::{App, Global};
use std::cell::{Cell, RefCell};
use std::time::Duration;

/// How long it may take until the window that gets the focus next says so (`WindowEvent.getOppositeWindow` tells at once).
const SETTLING: Duration = Duration::from_millis(50);

thread_local! {
    static ACTIVE_WINDOWS: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
    static LAST_WINDOW: Cell<u64> = const { Cell::new(0) };
    static CHANGES: RefCell<Option<mpsc::UnboundedSender<()>>> = const { RefCell::new(None) };
}

fn has_active_window() -> bool {
    ACTIVE_WINDOWS.with_borrow(|windows| !windows.is_empty())
}

/// What a window of the platform tells of itself.
pub struct WindowActivation(u64);

impl Default for WindowActivation {
    fn default() -> Self {
        Self(LAST_WINDOW.replace(LAST_WINDOW.get() + 1))
    }
}

impl WindowActivation {
    /// `updateState`.
    pub fn setter(&self) -> impl Fn(bool) + 'static {
        let own = self.0;
        move |is_active| Self::set(own, is_active)
    }

    fn set(own: u64, is_active: bool) {
        ACTIVE_WINDOWS.with_borrow_mut(|windows| {
            windows.retain(|window| *window != own);
            if is_active {
                windows.push(own);
            }
        });
        CHANGES.with_borrow(|changes| changes.as_ref().map(|changes| changes.unbounded_send(())));
    }
}

impl Drop for WindowActivation {
    fn drop(&mut self) {
        Self::set(self.0, false);
    }
}

/// `ApplicationActivationListener`: observe it to hear when the application gets the focus or loses it.
#[derive(Default)]
pub struct ApplicationActivation {
    is_active: bool,
}

impl Global for ApplicationActivation {}

impl ApplicationActivation {
    pub fn is_active(cx: &App) -> bool {
        cx.try_global::<Self>().is_some_and(|activation| activation.is_active)
    }
}

pub(crate) fn init(cx: &mut App) {
    let (sender, mut changes) = mpsc::unbounded();
    CHANGES.set(Some(sender));
    cx.spawn(async move |cx| {
        while changes.next().await.is_some() {
            if !has_active_window() {
                cx.background_executor().timer(SETTLING).await;
            }
            let is_active = has_active_window();
            cx.update(|cx| {
                if ApplicationActivation::is_active(cx) != is_active {
                    cx.set_global(ApplicationActivation { is_active });
                }
            });
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn another_window_of_its_own_keeps_it_active(cx: &mut gpui::TestAppContext) {
        cx.update(init);
        let (frame, dialog) = (WindowActivation::default(), WindowActivation::default());
        let after = |cx: &mut gpui::TestAppContext, time: Duration| {
            cx.run_until_parked_with_frame();
            cx.advance_clock(time);
            cx.run_until_parked_with_frame();
            cx.update(|cx| ApplicationActivation::is_active(cx))
        };
        assert!(!after(cx, SETTLING));
        frame.setter()(true);
        assert!(after(cx, Duration::ZERO));
        frame.setter()(false);
        assert!(after(cx, SETTLING / 2));
        dialog.setter()(true);
        assert!(after(cx, SETTLING * 2));
        // A window that is gone doesn't have the focus.
        drop(dialog);
        assert!(!after(cx, SETTLING * 2));
    }
}
