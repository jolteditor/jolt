//! Windows another window owns, as Swing's are (`new JDialog(owner)`): they keep the normal window
//! level and stay above their owner. `FloatingDecorator`, a floating tool window, is one.

use gpui::{AnyWindowHandle, App, Window, WindowKind};

/// The kind of a window that the active one owns, a `JDialog` with an owner. On Linux the system gets to know the owner: it keeps the
/// window above it and leaves it out of the taskbar, and a tiling window manager has it float. Elsewhere this would put the window
/// above those of other programs, so it is a normal one ([`order_above_owner`]).
pub fn kind() -> WindowKind {
    match cfg!(any(target_os = "linux", target_os = "freebsd")) {
        true => WindowKind::Floating,
        false => WindowKind::Normal,
    }
}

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

/// Takes windows off the screen until [`order_above_owner`] brings them back. Only macOS does that yet: elsewhere they stay.
pub fn hide(windows: impl IntoIterator<Item = AnyWindowHandle>, cx: &mut App) {
    #[cfg(target_os = "macos")]
    for handle in windows {
        let _ = handle.update(cx, |_, window, _| {
            if let Some(native) = mac::native_window(window) {
                // SAFETY: a live window, on the main thread.
                unsafe {
                    let _: () = objc2::msg_send![
                        native as *mut objc2::runtime::AnyObject,
                        orderOut: std::ptr::null_mut::<objc2::runtime::AnyObject>()
                    ];
                }
            }
        });
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (windows.into_iter().count(), cx);
}

/// Whether the window has a button that minimizes it. Only macOS changes that while the window is open.
pub fn set_minimizable(window: &Window, minimizable: bool) {
    #[cfg(target_os = "macos")]
    if let Some(native) = mac::native_window(window) {
        // `NSWindowStyleMaskMiniaturizable`.
        const MINIATURIZABLE: usize = 1 << 2;
        // SAFETY: a live window, on the main thread.
        unsafe {
            let native = native as *mut objc2::runtime::AnyObject;
            let mask: usize = objc2::msg_send![native, styleMask];
            let mask = if minimizable { mask | MINIATURIZABLE } else { mask & !MINIATURIZABLE };
            let _: () = objc2::msg_send![native, setStyleMask: mask];
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (window, minimizable);
}

/// Whether [`hide`] took the window off the screen, for development tools.
pub fn is_hidden(window: &Window) -> bool {
    #[cfg(target_os = "macos")]
    // SAFETY: a live window, on the main thread.
    return mac::native_window(window)
        .is_some_and(|native| unsafe { !objc2::msg_send![native as *mut objc2::runtime::AnyObject, isVisible] });
    #[cfg(not(target_os = "macos"))]
    {
        let _ = window;
        false
    }
}

/// `ComponentUtil.decorateWindowHeader`, for a frame or a dialog: on macOS the window has the
/// theme's appearance, whatever the system's, which the system draws its title, its buttons and
/// the line around it in. It follows the theme (`IJSwingUtilities.updateComponentTreeUI`). A popup
/// keeps the system's.
pub fn decorate_window_header(window: &mut Window, cx: &mut App) {
    #[cfg(target_os = "macos")]
    {
        mac::set_appearance(window, crate::ActiveTheme::theme(cx).is_dark());
        window
            .observe_global::<crate::Theme>(cx, |window, cx| mac::set_appearance(window, crate::ActiveTheme::theme(cx).is_dark()))
            .detach();
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (window, cx);
}

#[cfg(target_os = "macos")]
mod mac {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    pub(super) fn set_appearance(window: &gpui::Window, dark: bool) {
        use objc2_foundation::NSString;
        let Some(native) = native_window(window) else { return };
        let name = NSString::from_str(if dark { "NSAppearanceNameVibrantDark" } else { "NSAppearanceNameVibrantLight" });
        // SAFETY: a live window, on the main thread; `appearanceNamed:` returns an appearance or nil,
        // which `setAppearance:` takes too.
        unsafe {
            let appearance: *mut AnyObject = msg_send![objc2::class!(NSAppearance), appearanceNamed: &*name];
            let _: () = msg_send![native as *mut AnyObject, setAppearance: appearance];
        }
    }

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
