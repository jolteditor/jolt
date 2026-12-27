// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/ui/popup/AbstractPopup.java.

//! A popup of its owner's own content (`JBPopupFactory.createComponentPopupBuilder`), in a window
//! that takes the focus.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{AnyWindowHandle, App, Bounds, Entity, EventEmitter, Focusable, Pixels, Render, Window};

/// How a component popup shows.
pub struct ComponentPopup<E> {
    /// Where, on the screen.
    pub bounds: Bounds<Pixels>,
    /// It stays while the app is inactive (`setCancelOnWindowDeactivation(false)`).
    pub stays_when_inactive: bool,
    /// What the content is told when a click outside cancels the popup.
    pub dismissed: fn() -> E,
    /// The content's events that close the popup.
    pub closes: fn(&E) -> bool,
}

/// Opens `content` in a popup of `parent`. It closes with an event of its content's that says so,
/// and is dismissed as another window takes the focus.
pub fn show<V, E>(content: Entity<V>, popup: ComponentPopup<E>, parent: &mut Window, cx: &mut App)
where
    V: Render + Focusable + EventEmitter<E>,
    E: 'static,
{
    let ComponentPopup { bounds, stays_when_inactive, dismissed, closes } = popup;
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        titlebar: None,
        focus: true,
        kind: crate::popup_window::kind(parent),
        is_movable: true,
        is_resizable: false,
        is_minimizable: false,
        window_background: gpui::WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    // The popup's own listeners, dropped once it closes: its content may show again.
    let listeners: Rc<RefCell<Vec<gpui::Subscription>>> = Default::default();
    // Coming back to the app by a click on the owner is a click outside too.
    let owner = content.update(cx, |_, cx| {
        cx.observe_window_activation(parent, move |_, window, cx| {
            if window.is_window_active() {
                cx.emit(dismissed());
            }
        })
    });
    let owned = Cell::new(Some(crate::popup_window::Owned::by(parent)));
    let shown: Rc<Cell<Option<AnyWindowHandle>>> = Default::default();
    let closed = Rc::new(Cell::new(false));
    let answer = cx.subscribe(&content, {
        let (window, closed, listeners) = (shown.clone(), closed.clone(), listeners.clone());
        move |_, event: &E, cx| {
            if !closes(event) || closed.replace(true) {
                return;
            }
            owned.take();
            let (window, listeners) = (window.take(), listeners.clone());
            cx.defer(move |cx| {
                listeners.take();
                if let Some(window) = window {
                    window.update(cx, |_, window, _| window.remove_window()).ok();
                }
            });
        }
    });
    listeners.borrow_mut().extend([owner, answer]);
    let own = listeners;
    let task = cx.open_window(options, move |window, cx| {
        // A heavyweight popup (`AbstractPopup.show`), showing the default border.
        let border = crate::popup_window::default_border(cx);
        crate::popup_window::configure(window, crate::popup_window::PopupCornerType::RoundedWindow, Some(border), cx);
        crate::popup_window::normal_level(window);
        let left = content.update(cx, |_, cx| {
            cx.observe_window_activation(window, move |_, window, cx| {
                if window.is_window_active() {
                    return;
                }
                // Which window is active is known once the activation settles.
                let own = window.window_handle();
                cx.spawn(async move |this, cx| {
                    let settled = std::time::Duration::from_millis(50);
                    cx.background_executor().timer(settled).await;
                    // One of its own popups may have the focus, and leave it to another window.
                    if crate::popup_window::owns_popup(own.window_id()) {
                        crate::popup_window::popups_closed(own.window_id()).await;
                        cx.background_executor().timer(settled).await;
                    }
                    this.update(cx, |_, cx| {
                        let left = own.update(cx, |_, window, _| !window.is_window_active()).unwrap_or(false);
                        let left = left && !crate::popup_window::owns_popup(own.window_id());
                        if left && (!stays_when_inactive || cx.active_window().is_some()) {
                            cx.emit(dismissed());
                        }
                    })
                    .ok();
                })
                .detach();
            })
        });
        own.borrow_mut().push(left);
        let focus = content.focus_handle(cx);
        window.focus(&focus, cx);
        content
    });
    cx.spawn(async move |cx| {
        let Ok(window) = task.await else { return };
        if closed.get() {
            cx.update(|cx| _ = window.update(cx, |_, window, _| window.remove_window()));
        } else {
            shown.set(Some(window.into()));
        }
    })
    .detach();
}
