//! Files dragged in from another program and dropped on an element.

use std::path::PathBuf;

use gpui::{App, Div, DragMoveEvent, ExternalPaths, InteractiveElement as _, MouseButton, MouseMoveEvent, PlatformInput, Stateful, Window};

/// Calls `dropped` with the files another program's drag drops on the element.
///
/// After a key gpui takes nothing to be under the pointer until the mouse moves, and files coming over the window don't count as
/// that: they would drop on nothing. So they move the mouse.
pub fn on_files_dropped(element: Stateful<Div>, dropped: impl Fn(&[PathBuf], &mut Window, &mut App) + 'static) -> Stateful<Div> {
    element
        .on_drag_move(|event: &DragMoveEvent<ExternalPaths>, window, cx| {
            if window.last_input_was_keyboard() {
                let position = event.event.position;
                window.defer(cx, move |window, cx| {
                    let moved = MouseMoveEvent { position, pressed_button: Some(MouseButton::Left), modifiers: window.modifiers() };
                    window.dispatch_event(PlatformInput::MouseMove(moved), cx);
                });
            }
        })
        .on_drop(move |paths: &ExternalPaths, window, cx| dropped(paths.paths(), window, cx))
}
