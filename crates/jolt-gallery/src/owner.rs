//! What an editor does for the popups that leave it the focus: it gives them keys, and closes them.

use gpui::{App, Context, Keystroke, Subscription, Window};

/// Has such a popup. A press elsewhere closes it too, which is up to what the owner draws (`on_mouse_down_out`).
pub trait Owner: Sized + 'static {
    /// A key was pressed; whether the popup took it.
    fn key(&mut self, key: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool;

    fn close(&mut self, cx: &mut Context<Self>);

    /// Whether a press in the popup has brought it the focus.
    fn has_focus(&self, _: &mut App) -> bool {
        false
    }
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
    let activation = jolt_ui::popup_window::close_unless_focused(window, cx, O::has_focus, O::close);
    let origin = window.bounds().origin;
    let moved = cx.observe_window_bounds(window, move |this, window, cx| {
        if window.bounds().origin != origin {
            this.close(cx);
        }
    });
    [keys, activation, moved]
}
