//! How far apart macOS's window buttons are in a title bar of the app's own.

use gpui::PlatformWindow;
use objc2::msg_send;
use objc2::runtime::AnyObject;
use objc2_foundation::{NSPoint, NSRect};

/// Has the minimize and zoom buttons `spacing` apart after the close button, whose place gpui sets. gpui keeps the
/// distance it finds, but the system goes back to its own when it lays its title bar out again.
pub(super) fn space(window: &dyn PlatformWindow, spacing: f64) {
    let Some(view) = super::native_view(window) else { return };
    // SAFETY: AppKit's documented methods of the live window that shows gpui's view, called on the main thread, which is the
    // only one that runs the app's code; `standardWindowButton:` takes `NSWindowButton` values 0 to 2, and every object is
    // checked for nil.
    unsafe {
        let window: *mut AnyObject = msg_send![view, window];
        if window.is_null() {
            return;
        }
        let close: *mut AnyObject = msg_send![window, standardWindowButton: 0usize];
        if close.is_null() {
            return;
        }
        let close: NSRect = msg_send![close, frame];
        for kind in 1..3usize {
            let button: *mut AnyObject = msg_send![window, standardWindowButton: kind];
            if button.is_null() {
                continue;
            }
            let frame: NSRect = msg_send![button, frame];
            let x = close.origin.x + spacing * kind as f64;
            if frame.origin.x != x {
                let _: () = msg_send![button, setFrameOrigin: NSPoint::new(x, frame.origin.y)];
                let _: () = msg_send![button, updateTrackingAreas];
            }
        }
    }
}
