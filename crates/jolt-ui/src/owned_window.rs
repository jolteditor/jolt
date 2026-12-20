//! Windows another window owns, as Swing's are (`new JDialog(owner)`): they keep the normal window
//! level and stay above their owner. `FloatingDecorator`, a floating tool window, is one.

use gpui::{AnyWindowHandle, App, Window};

/// Orders each of `owned` just above `owner`, as the system does for the windows a Swing window
/// owns when that owner comes to the front.
pub fn order_above_owner(owner: &Window, owned: impl IntoIterator<Item = AnyWindowHandle>, cx: &mut App) {
    #[cfg(target_os = "macos")]
    {
        let Some(owner) = mac::native_window(owner) else { return };
        // SAFETY: a live window, on the main thread.
        let number: isize = unsafe { objc2::msg_send![owner as *mut objc2::runtime::AnyObject, windowNumber] };
        for handle in owned {
            let _ = handle.update(cx, |_, window, _| {
                if let Some(native) = mac::native_window(window) {
                    // SAFETY: as above; `NSWindowAbove` is 1.
                    unsafe {
                        let _: () = objc2::msg_send![
                            native as *mut objc2::runtime::AnyObject,
                            orderWindow: 1isize,
                            relativeTo: number
                        ];
                    }
                }
            });
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (owner, owned.into_iter().count(), cx);
}

#[cfg(target_os = "macos")]
mod mac {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    /// The window's `NSWindow`, by address.
    pub(super) fn native_window(window: &gpui::Window) -> Option<usize> {
        let handle = HasWindowHandle::window_handle(window).ok()?;
        let RawWindowHandle::AppKit(handle) = handle.as_raw() else { return None };
        let view = handle.ns_view.as_ptr().cast::<AnyObject>();
        // SAFETY: the handle's view is the window's live content view, on the main thread.
        let native: *mut AnyObject = unsafe { msg_send![view, window] };
        (!native.is_null()).then_some(native as usize)
    }
}
