//! X11 on Wayland desktops, through the X server that they run for programs without support for Wayland (Xwayland).
//!
//! Wayland leaves the place of a window to the desktop. A popup has to be an `xdg_popup` with a place in the window that it belongs
//! to, and never has the keyboard. Jolt's popups are windows with a place on the screen that take the keyboard, so on Wayland a menu
//! doesn't show and a tooltip is in the middle of the window.

use std::ffi::OsStr;

use gpui::GraphicalEnvironment;

/// Set to run on Wayland all the same.
const WAYLAND: &str = "JOLT_WAYLAND";

/// The environment to connect to a display server with: without Wayland where there is X11 too.
pub fn instead_of_wayland(environment: GraphicalEnvironment) -> GraphicalEnvironment {
    if std::env::var_os(WAYLAND).is_some() { environment } else { with_x11(environment) }
}

fn with_x11(mut environment: GraphicalEnvironment) -> GraphicalEnvironment {
    if environment.x11_display.as_deref().is_some_and(|display| display != OsStr::new("")) {
        environment.wayland_display = None;
    }
    environment
}

#[cfg(test)]
mod tests {
    use super::*;

    fn displays(wayland: Option<&str>, x11: Option<&str>) -> (bool, bool) {
        let mut environment = GraphicalEnvironment::detect();
        environment.wayland_display = wayland.map(Into::into);
        environment.x11_display = x11.map(Into::into);
        let chosen = with_x11(environment);
        (chosen.wayland_display.is_some(), chosen.x11_display.is_some())
    }

    #[test]
    fn x11_comes_before_wayland() {
        assert_eq!(displays(Some("wayland-0"), Some(":0")), (false, true));
        assert_eq!(displays(None, Some(":0")), (false, true));
        // A desktop without Xwayland.
        assert_eq!(displays(Some("wayland-0"), None), (true, false));
        assert_eq!(displays(Some("wayland-0"), Some("")), (true, true));
    }
}
