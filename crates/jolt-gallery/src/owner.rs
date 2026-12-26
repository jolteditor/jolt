//! What an editor does for the popups that leave it the focus: it gives them keys, and closes them.

use gpui::{Context, Keystroke, Subscription, Window};

/// Has such a popup. A press elsewhere closes it too, which is up to what the owner draws (`on_mouse_down_out`).
pub trait Owner: Sized + 'static {
    /// A key was pressed; whether the popup took it.
    fn key(&mut self, key: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool;

    fn close(&mut self, cx: &mut Context<Self>);
}

/// Gives keys to the popup, and closes it as the window moves or another one takes the focus. Until this is dropped.
pub fn watch<O: Owner>(window: &mut Window, cx: &mut Context<O>) -> [Subscription; 3] {
    let (this, owner) = (cx.weak_entity(), window.window_handle());
    let keys = cx.intercept_keystrokes(move |event, window, cx| {
        let is_ours = window.window_handle() == owner;
        if is_ours && this.update(cx, |this, cx| this.key(&event.keystroke, window, cx)).unwrap_or(false) {
            cx.stop_propagation();
        }
    });
    let activation = cx.observe_window_activation(window, |this, window, cx| {
        if !window.is_window_active() {
            this.close(cx);
        }
    });
    let origin = window.bounds().origin;
    let moved = cx.observe_window_bounds(window, move |this, window, cx| {
        if window.bounds().origin != origin {
            this.close(cx);
        }
    });
    [keys, activation, moved]
}
