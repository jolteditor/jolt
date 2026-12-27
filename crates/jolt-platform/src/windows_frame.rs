//! Where the content of a window is on Windows.
//!
//! gpui's bounds are those of the frame that can be seen: with the line around the window and a title bar of the system's. Those of a
//! window here are its content's, as on the other systems: a popup's is as large as what it shows, at the place that it was given.

use gpui::{Bounds, Pixels, PlatformWindow, point, px, size};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, GetWindowRect, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos};

/// Makes a window that was just opened larger by what is around its content, which then is where the window was to be.
pub(crate) fn make_room(window: &dyn PlatformWindow) {
    if let Err(error) = grow(window) {
        log::warn!("Could not put a window in its place: {error}");
    }
}

fn grow(window: &dyn PlatformWindow) -> windows::core::Result<()> {
    let hwnd = window.get_raw_handle();
    let scale = window.scale_factor();
    let frame = window.bounds().map(|value| (f32::from(value) * scale).round() as i32);
    let content = content(hwnd)?;
    let (left, top) = (content.left - frame.left(), content.top - frame.top());
    let (right, bottom) = (frame.right() - content.right, frame.bottom() - content.bottom);
    if (left, top, right, bottom) == (0, 0, 0, 0) {
        return Ok(());
    }
    let mut all = RECT::default();
    // SAFETY: the window is open, and the rectangle is writable.
    unsafe {
        GetWindowRect(hwnd, &mut all)?;
        let (width, height) = (all.right - all.left + left + right, all.bottom - all.top + top + bottom);
        SetWindowPos(hwnd, None, all.left - left, all.top - top, width, height, SWP_NOZORDER | SWP_NOACTIVATE)
    }
}

/// Where a window's content is on the screen, in the system's units.
pub(crate) fn content_bounds(window: &dyn PlatformWindow) -> Option<Bounds<Pixels>> {
    let content = content(window.get_raw_handle()).ok()?;
    let origin = point(content.left as f32, content.top as f32);
    let size = size((content.right - content.left) as f32, (content.bottom - content.top) as f32);
    let scale = window.scale_factor();
    Some(Bounds::new(origin.map(|value| px(value / scale)), size.map(|value| px(value / scale))))
}

/// The same in pixels.
fn content(hwnd: HWND) -> windows::core::Result<RECT> {
    let (mut content, mut origin) = (RECT::default(), POINT::default());
    // SAFETY: the window is open, and what is written to is writable.
    unsafe {
        GetClientRect(hwnd, &mut content)?;
        ClientToScreen(hwnd, &mut origin).ok()?;
    }
    Ok(RECT { left: origin.x, top: origin.y, right: origin.x + content.right, bottom: origin.y + content.bottom })
}
