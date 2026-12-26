//! What gpui leaves to do for a window without the system's title bar on Windows.
//!
//! Its place: gpui takes the frame to be as thick above the content as below it, but there is none above, as gpui itself gives
//! that room to the content (`handle_calc_client_size`). So the window would open half of the frame's thickness too high, and a
//! popup away from what it belongs to.
//!
//! Its first moment: the window is on the screen before anything is drawn in it, and shows a line of its white title bar.
//! gpui shows it as it opens it, so only a hook gets to the window before that.

use std::cell::Cell;

use gpui::{Pixels, PlatformWindow, px};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAK, DwmSetWindowAttribute};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CWPSTRUCT, CallNextHookEx, GetClientRect, GetWindowRect, HHOOK, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
    SetWindowsHookExW, UnhookWindowsHookEx, WH_CALLWNDPROC, WM_SHOWWINDOW,
};

/// Moves a window that was just opened to where it was meant to be. Returns how far down that is, which gpui also adds to
/// the place that it gives for opening the window at again.
pub(crate) fn correct(window: &dyn PlatformWindow) -> Pixels {
    match lower(window.get_raw_handle()) {
        Ok(moved) => px(moved as f32 / window.scale_factor()),
        Err(error) => {
            log::warn!("Could not put a window in its place: {error}");
            px(0.)
        }
    }
}

/// While it lives, the windows of this thread that show themselves are off the screen from the start, until their [`Cloak`] is
/// taken off.
pub(crate) struct CloakAsShown(Option<HHOOK>);

impl CloakAsShown {
    pub fn new() -> Self {
        // SAFETY: the function is part of this program, and is only called on this thread.
        let hook = unsafe { SetWindowsHookExW(WH_CALLWNDPROC, Some(before_message), None, GetCurrentThreadId()) };
        Self(hook.inspect_err(|error| log::warn!("Could not hide a window before it shows: {error}")).ok())
    }
}

impl Drop for CloakAsShown {
    fn drop(&mut self) {
        if let Some(hook) = self.0.take() {
            // SAFETY: the hook is the one that was set.
            if let Err(error) = unsafe { UnhookWindowsHookEx(hook) } {
                log::warn!("Could not remove a window hook: {error}");
            }
        }
    }
}

/// Sees every message sent to a window of this thread before the window does.
unsafe extern "system" fn before_message(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        // SAFETY: with such a code it points to the message.
        let message = unsafe { &*(lparam.0 as *const CWPSTRUCT) };
        if message.message == WM_SHOWWINDOW && message.wParam.0 != 0 {
            set_cloaked(message.hwnd, true);
        }
    }
    // SAFETY: passes on what was given.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// Keeps a window that was just opened off the screen until something is drawn in it.
pub(crate) struct Cloak(Cell<Option<HWND>>);

impl Cloak {
    pub fn put_on(window: &dyn PlatformWindow) -> Self {
        let hwnd = window.get_raw_handle();
        Self(Cell::new(set_cloaked(hwnd, true).then_some(hwnd)))
    }

    /// The window has drawn itself.
    pub fn take_off(&self) {
        if let Some(hwnd) = self.0.take() {
            set_cloaked(hwnd, false);
        }
    }
}

fn set_cloaked(hwnd: HWND, cloaked: bool) -> bool {
    let value = windows::core::BOOL::from(cloaked);
    // SAFETY: the window is open, and the attribute is a `BOOL`.
    let set = unsafe { DwmSetWindowAttribute(hwnd, DWMWA_CLOAK, (&raw const value).cast(), size_of_val(&value) as u32) };
    if let Err(error) = &set {
        log::warn!("Could not hide or show a window: {error}");
    }
    set.is_ok()
}

fn lower(hwnd: HWND) -> windows::core::Result<i32> {
    let (mut frame, mut content) = (RECT::default(), RECT::default());
    // SAFETY: the window is open, and the rectangles are writable.
    unsafe {
        GetWindowRect(hwnd, &mut frame)?;
        GetClientRect(hwnd, &mut content)?;
    }
    // What `calculate_window_rect` took from the top.
    let above = ((frame.bottom - frame.top) - (content.bottom - content.top)) / 2;
    if above != 0 {
        // SAFETY: the window is open.
        unsafe { SetWindowPos(hwnd, None, frame.left, frame.top + above, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE)? }
    }
    Ok(above)
}
