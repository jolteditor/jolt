// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ui/docking/impl/DockManagerImpl.kt
// - platform/platform-impl/src/com/intellij/ui/drag/DialogDragImageView.kt
// - platform/util/ui/src/com/intellij/ui/ScreenUtil.java

//! A click-through drag image which can follow a captured drag beyond the
//! source window. Wayland uses the in-window image, like GlassPaneDragImageView.

use gpui::{
    AnyWindowHandle, App, Bounds, Context, Entity, Pixels, Point, Render, Size, Window, WindowBounds, WindowKind, WindowOptions, point, px,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{cell::Cell, rc::Rc};

/// Offset GPUI's drag anchor so the preview stays centred on the pointer.
/// An in-window preview follows the nearest edge once the pointer leaves.
pub fn inline_offset(pointer: Point<Pixels>, anchor: Point<Pixels>, size: Size<Pixels>, viewport: Size<Pixels>) -> Point<Pixels> {
    let origin = pointer - center(size);
    let x = origin.x.clamp(px(0.), (viewport.width - size.width).max(px(0.)));
    let y = origin.y.clamp(px(0.), (viewport.height - size.height).max(px(0.)));
    point(x, y) - (pointer - anchor)
}
fn center(size: Size<Pixels>) -> Point<Pixels> {
    point((size.width / 2.).floor(), (size.height / 2.).floor())
}
/// DockManagerImpl.createNewDockContainerFor centres the preferred editor
/// size at the device point, then ScreenUtil moves and crops the rectangle.
fn fit_drop(pointer: Point<Pixels>, preferred: Size<Pixels>, work: Bounds<Pixels>, decoration: Pixels) -> Bounds<Pixels> {
    let width = preferred.width.min(work.size.width);
    let height = preferred.height.min((work.size.height - decoration).max(px(1.)));
    let origin = pointer - center(preferred);
    let left = origin.x.clamp(work.left(), work.right() - width);
    let top = origin.y.clamp(work.top(), (work.bottom() - height - decoration).max(work.top()));
    Bounds::new(point(left, top), gpui::size(width, height))
}

/// Test a drop in native screen coordinates. AppKit's y-axis is inverted,
/// and Win32 may use a different backing scale for each window.
pub fn over_rect(source: &Window, pointer: Point<Pixels>, target: &Window, rect: Bounds<Pixels>) -> bool {
    let Some(p) = Platform::screen(source, pointer) else { return false };
    let Some(a) = Platform::screen(target, rect.origin) else { return false };
    let Some(b) = Platform::screen(target, rect.bottom_right()) else { return false };
    p.x >= a.x.min(b.x) && p.x < a.x.max(b.x) && p.y >= a.y.min(b.y) && p.y < a.y.max(b.y)
}

/// Convert the pointer into the coordinate space expected by the destination
/// GPUI display. Cocoa uses display-local points, Windows global logical pixels.
pub fn detached_bounds(
    source: &Window,
    pointer: Point<Pixels>,
    preferred: Size<Pixels>,
    cx: &App,
) -> (Option<gpui::DisplayId>, Bounds<Pixels>) {
    #[allow(unused_mut)]
    let mut position = source.bounds().origin + pointer;
    let mut display = source.display(cx).or_else(|| cx.primary_display());

    #[cfg(target_os = "macos")]
    let decoration = 'decoration: {
        use objc2_app_kit::{NSWindow, NSWindowStyleMask};
        use objc2_core_graphics::{CGDisplayBounds, CGMainDisplayID};
        // The system's points in the units of the zoomed UI, as those of the displays are.
        let units = |value: f64| px(value as f32 / crate::ide_scale::factor());
        // GPUI's window bounds describe the content size but the frame's
        // top-left. Leave room for the native, non-transparent title bar.
        let style =
            NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Resizable | NSWindowStyleMask::Miniaturizable;
        // A test isn't on the main thread, and has no screens to look for.
        let Some(main) = objc2::MainThreadMarker::new() else { break 'decoration px(0.) };
        let frame = NSWindow::frameRectForContentRect_styleMask(Default::default(), style, main);
        let decoration = units(frame.size.height);
        // AppKit's origin is at the lower left of the primary display.
        // CGDisplayBounds uses its upper left. Both already use points,
        // independently of the Retina backing scale.
        if let Some(p) = Platform::screen(source, pointer) {
            let p = crate::ide_scale::from_screen(p);
            let global = point(p.x, units(CGDisplayBounds(CGMainDisplayID()).size.height) - p.y);
            let displays = cx.displays();
            // CGGetActiveDisplayList can be empty when the screens sleep.
            // GPUI then opens on the primary display, whose local coordinates
            // equal global coordinates. NSScreen retains all online work areas.
            if displays.is_empty() {
                let primary_height = CGDisplayBounds(CGMainDisplayID()).size.height;
                let bounds = |rect: objc2_foundation::NSRect| {
                    Bounds::new(
                        point(units(rect.origin.x), units(primary_height - rect.origin.y - rect.size.height)),
                        gpui::size(units(rect.size.width), units(rect.size.height)),
                    )
                };
                let screens = objc2_app_kit::NSScreen::screens(main);
                if let Some(screen) = screens.iter().find(|s| bounds(s.frame()).contains(&global)) {
                    return (None, fit_drop(global, preferred, bounds(screen.visibleFrame()), decoration));
                }
            }
            for candidate in displays {
                let origin = CGDisplayBounds(u64::from(candidate.id()) as u32).origin;
                let local = global - point(units(origin.x), units(origin.y));
                if candidate.bounds().contains(&local) {
                    position = local;
                    display = Some(candidate);
                    break;
                }
            }
        }
        decoration
    };
    #[cfg(not(target_os = "macos"))]
    let decoration = px(0.);
    #[cfg(target_os = "windows")]
    if let Some(p) = Platform::screen(source, pointer) {
        use windows_sys::Win32::Graphics::Gdi::*;
        let device = windows_sys::Win32::Foundation::POINT { x: f32::from(p.x) as i32, y: f32::from(p.y) as i32 };
        // SAFETY: the monitor handle comes from MonitorFromPoint and info
        // is a writable MONITORINFO with its size initialized.
        let monitor = unsafe { MonitorFromPoint(device, MONITOR_DEFAULTTONEAREST) };
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if let Some(candidate) = cx.displays().into_iter().find(|d| u64::from(d.id()) == monitor as u64)
            && unsafe { GetMonitorInfoW(monitor, &mut info) } != 0
        {
            let physical = (info.rcMonitor.right - info.rcMonitor.left) as f32;
            position = p * (f32::from(candidate.bounds().size.width) / physical);
            display = Some(candidate);
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    if let Some(candidate) = cx.displays().into_iter().find(|d| d.bounds().contains(&position)) {
        display = Some(candidate);
    }
    let Some(display) = display else { return (None, Bounds::centered_at(position, preferred)) };
    (Some(display.id()), fit_drop(position, preferred, display.visible_bounds(), decoration))
}

/// DockManagerImpl.DragImageDialog sets a transparency ratio of 0.1.
pub const DIALOG_OPACITY: f32 = 1. - 0.1;

/// How a drag's window looks.
#[derive(Clone, Copy)]
pub struct DragLook {
    /// The whole window's opacity (`Window.setOpacity`), its shadow and rim with it.
    pub opacity: f32,
    pub shadow: bool,
    /// `WindowRoundedCornersManager.setRoundedCorners`.
    pub radius: Option<f32>,
}

pub struct DragWindow {
    look: DragLook,
    handle: Cell<Option<AnyWindowHandle>>,
    position: Cell<Bounds<Pixels>>,
    platform: Platform,
}

struct Platform {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    executor: gpui::ForegroundExecutor,
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    pending: Rc<Cell<Option<Bounds<Pixels>>>>,
    #[cfg(target_os = "linux")]
    connection: x11rb::rust_connection::RustConnection,
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
impl Platform {
    // Moving a native window can synchronously invoke GPUI's on_moved
    // callback. Release the App borrow first and coalesce queued positions.
    fn queue_move(&self, origin: Bounds<Pixels>, place: impl FnOnce(Bounds<Pixels>) + 'static) {
        if self.pending.replace(Some(origin)).is_some() {
            return;
        }
        let pending = Rc::downgrade(&self.pending);
        self.executor
            .spawn(async move {
                if let Some(pending) = pending.upgrade()
                    && let Some(origin) = pending.take()
                {
                    place(origin);
                }
            })
            .detach();
    }
}

fn raw(window: &Window) -> Option<RawWindowHandle> {
    Some(HasWindowHandle::window_handle(window).ok()?.as_raw())
}

impl DragWindow {
    /// Bind the popup lifetime to GPUI's drag view. A drop, cancellation or
    /// source-window teardown all release that view, even on a very short drag.
    pub fn open<T: 'static, V: Render + 'static>(
        content: Entity<V>,
        size: Size<Pixels>,
        source: &Window,
        cx: &mut Context<T>,
    ) -> Option<Rc<Self>> {
        use crate::ActiveTheme;
        let radius = cx.theme().is_islands().then(|| f32::from(crate::popup_menu::window_corner_radius(cx.theme())));
        let look = DragLook { opacity: DIALOG_OPACITY, shadow: false, radius };
        Self::open_at(content, Bounds::new(source.mouse_position() - center(size), size), look, source, cx)
    }

    /// Opens it at `bounds` in `source`.
    pub fn open_at<T: 'static, V: Render + 'static>(
        content: Entity<V>,
        bounds: Bounds<Pixels>,
        look: DragLook,
        source: &Window,
        cx: &mut Context<T>,
    ) -> Option<Rc<Self>> {
        let platform = Platform::new(source, cx)?;
        let Bounds { origin, size } = bounds;
        let image = Rc::new(Self {
            look,
            handle: Cell::new(None),
            position: Cell::new(Bounds::new(Platform::screen(source, origin)?, size)),
            platform,
        });
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(source.bounds().origin + origin, size))),
            titlebar: None,
            window_background: gpui::WindowBackgroundAppearance::Transparent,
            focus: false,
            kind: WindowKind::PopUp,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            ..Default::default()
        };
        let weak = Rc::downgrade(&image);
        let task = cx.open_window(options, move |window, _| {
            // WindowRoundedCornersManager rounds the entire dialog, including
            // any image that paints all the way into its corners.
            if let Some(radius) = look.radius {
                round_corners(window, radius);
            }
            if let Some(image) = weak.upgrade() {
                image.platform.place(window, image.position.get(), Some(image.look));
            }
            content
        });
        let weak = Rc::downgrade(&image);
        cx.spawn(async move |_, cx| {
            let Ok(handle) = task.await else { return };
            let _ = cx.update(|cx| {
                if let Some(image) = weak.upgrade() {
                    image.handle.set(Some(handle.into()));
                    let _ = handle.update(cx, |_, window, _| image.platform.place(window, image.position.get(), None));
                } else {
                    let _ = handle.update(cx, |_, window, _| window.remove_window());
                }
            });
        })
        .detach();
        let close = image.clone();
        cx.on_release(move |_, cx| {
            if let Some(handle) = close.handle.take() {
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, window, _| window.remove_window());
                });
            }
        })
        .detach();
        Some(image)
    }
    pub fn visible(&self) -> bool {
        self.handle.get().is_some()
    }
    pub fn move_to(&self, source: &Window, pointer: Point<Pixels>, size: Size<Pixels>, cx: &mut App) {
        self.place(source, Bounds::new(pointer - center(size), size), cx)
    }
    /// Moves it to `bounds` in `source`.
    pub fn place(&self, source: &Window, bounds: Bounds<Pixels>, cx: &mut App) {
        let Some(position) = Platform::screen(source, bounds.origin) else { return };
        let position = Bounds::new(position, bounds.size);
        if self.position.replace(position) == position {
            return;
        }
        if let Some(handle) = self.handle.get() {
            let _ = handle.update(cx, |_, window, _| self.platform.place(window, position, None));
        }
    }
}

/// The window's `NSWindow`, or its `HWND` on Windows.
#[cfg(target_os = "macos")]
pub(crate) fn native_window(window: &Window) -> Option<objc2::rc::Retained<objc2_app_kit::NSWindow>> {
    Platform::view(window)?.window()
}
#[cfg(target_os = "windows")]
pub(crate) fn native_window(window: &Window) -> Option<isize> {
    let RawWindowHandle::Win32(handle) = raw(window)? else { return None };
    Some(handle.hwnd.get())
}

/// Whether Windows rounds windows and gives them a border (`WindowRoundedCornersManager.isAvailable`): Windows 11 does.
#[cfg(target_os = "windows")]
pub(crate) fn windows_rounds_corners() -> bool {
    use windows_sys::Win32::System::SystemInformation::OSVERSIONINFOW;
    static ROUNDS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ROUNDS.get_or_init(|| {
        let mut version = OSVERSIONINFOW { dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32, ..Default::default() };
        // SAFETY: the structure is writable and has its size.
        let status = unsafe { windows_sys::Wdk::System::SystemServices::RtlGetVersion(&mut version) };
        status == 0 && version.dwBuildNumber >= 22000
    })
}

/// Sets an attribute of a window that the desktop's compositor draws. An older Windows doesn't know it and leaves the window as it is.
#[cfg(target_os = "windows")]
fn set_frame_attribute(window: &Window, attribute: i32, value: u32) {
    let Some(hwnd) = native_window(window).filter(|_| windows_rounds_corners()) else { return };
    // SAFETY: the window is alive, and these attributes take four bytes.
    unsafe {
        windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute(
            hwnd as _,
            attribute as _,
            (&raw const value).cast(),
            std::mem::size_of::<u32>() as u32,
        );
    }
}

/// Rounds a window's corners to `radius` as JBR's `RoundedCornersManager` does for a popup
/// (`WindowRoundedCornersManager.setRoundedCorners`): the window's view clipped to it. Windows 11 has two
/// radiuses, 4 and 8 pixels (`windowsCornerPreset`).
pub(crate) fn round_corners(window: &Window, radius: f32) {
    #[cfg(target_os = "macos")]
    if let Some(layer) = Platform::view(window).and_then(|v| v.layer()) {
        layer.setCornerRadius(f64::from(radius * crate::ide_scale::factor()));
        layer.setMasksToBounds(true);
        // The layer and the window are see-through outside the rounded corners.
        layer.setOpaque(false);
    }
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::Graphics::Dwm::{DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DWMWCP_ROUNDSMALL};
        let preset = if radius >= 8. { DWMWCP_ROUND } else { DWMWCP_ROUNDSMALL };
        set_frame_attribute(window, DWMWA_WINDOW_CORNER_PREFERENCE as i32, preset as u32);
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let _ = (window, radius);
}

/// Gives a window's view a border `width` pixels wide in `color`, inside its bounds and over its
/// content (`CALayer.borderWidth`), as JBR's `RoundedCornersManager` does for a popup's window
/// with a border color. On Windows 11 the border is the system's, whose width is its own.
pub(crate) fn border_layer(window: &Window, width: f32, color: gpui::Hsla) {
    #[cfg(target_os = "macos")]
    if let Some(layer) = Platform::view(window).and_then(|v| v.layer()) {
        let rgba = color.to_rgb();
        // In the device's color space, as the window's content is drawn: no color conversion.
        let space = objc2_core_graphics::CGColorSpace::new_device_rgb();
        let components = [rgba.r as f64, rgba.g as f64, rgba.b as f64, rgba.a as f64];
        // SAFETY: the components are the device RGB space's three and an alpha.
        let color = unsafe { objc2_core_graphics::CGColor::new(space.as_deref(), components.as_ptr()) };
        layer.setBorderWidth(f64::from(width));
        layer.setBorderColor(color.as_deref());
    }
    #[cfg(target_os = "windows")]
    {
        let _ = width;
        // A `COLORREF`: the red in the lowest byte.
        let rgba = color.to_rgb();
        let [red, green, blue] = [rgba.r, rgba.g, rgba.b].map(|part| (part * 255.).round() as u32);
        let color = red | green << 8 | blue << 16;
        set_frame_attribute(window, windows_sys::Win32::Graphics::Dwm::DWMWA_BORDER_COLOR as i32, color);
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let _ = (window, width, color);
}

/// Makes a newly opened window an undecorated popup's (a `JWindow`, as `PopupFactory` makes
/// them): rounded to `radius`, borderless, with the system's shadow when `shadow`, and letting the
/// mouse through when `click_through`. GPUI's windows are titled even without a title bar, and
/// AppKit clips a titled window's corners with its own, larger panel radius. The style changes
/// once GPUI has let go of the window, as AppKit calls back into it.
pub(crate) fn make_popup(window: &Window, radius: Option<f32>, shadow: bool, click_through: bool, cx: &App) {
    if let Some(radius) = radius {
        round_corners(window, radius);
    }
    #[cfg(target_os = "macos")]
    if let Some(native) = Platform::view(window).and_then(|v| v.window()) {
        native.setIgnoresMouseEvents(click_through);
        // Unseen until it is borderless: for the frames between, AppKit would draw the titled
        // window's frame and shadow around it.
        native.setHasShadow(false);
        native.setAlphaValue(0.);
        cx.foreground_executor()
            .spawn(async move {
                use objc2_app_kit::NSWindowStyleMask;
                // Only a popup's panel leaves the app inactive on a click, not a dialog's window.
                let nonactivating = native.styleMask() & NSWindowStyleMask::NonactivatingPanel;
                // Leaving the titled style drops the first responder, without which the window's
                // view gets no keys and AppKit beeps at each.
                let responder = native.firstResponder();
                native.setStyleMask(NSWindowStyleMask::Borderless | nonactivating);
                native.makeFirstResponder(responder.as_deref());
                native.setBackgroundColor(Some(&objc2_app_kit::NSColor::clearColor()));
                native.setOpaque(false);
                native.setHasShadow(shadow);
                native.invalidateShadow();
                native.setAlphaValue(1.);
            })
            .detach();
    }
    #[cfg(target_os = "linux")]
    if click_through {
        match raw(window) {
            Some(RawWindowHandle::Xcb(handle)) => with_x11(|connection| let_mouse_through(connection, handle.window.get())),
            _ => window.set_input_region(Some(&[])),
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (shadow, click_through, cx);
}

/// Keeps popups' windows (`WindowKind::PopUp`) from becoming the main one, as AWT's `Window` never
/// does, unlike `Frame` and `Dialog`: their owner stays that, its window buttons colored.
pub(crate) fn init() {
    #[cfg(target_os = "macos")]
    unfocusable::patch_panels();
}

/// Makes a newly opened popup window unable to take focus (`MovablePopup`'s window, whose
/// `setFocusableWindowState` stays false): a click on it leaves the owner the key window, so the
/// owner keeps its active look and its focus. GPUI's windows can all become key: the window is
/// marked, and its class answers `canBecomeKeyWindow` and `canBecomeMainWindow` with NO for a
/// marked window, as it did before for the others. On Windows gpui does it for a popup that is opened
/// without the focus, on Linux the platform (`popup_window::set_linux_popups`).
#[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
pub(crate) fn make_unfocusable(window: &Window) {
    #[cfg(target_os = "macos")]
    if let Some(native) = Platform::view(window).and_then(|v| v.window()) {
        unfocusable::mark(objc2::rc::Retained::as_ptr(&native) as *mut objc2::runtime::AnyObject);
    }
}

#[cfg(target_os = "macos")]
mod unfocusable {
    use objc2::ffi;
    use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
    use objc2::sel;
    use std::collections::HashMap;
    use std::sync::Mutex;

    type CanBecome = unsafe extern "C-unwind" fn(*mut AnyObject, Sel) -> Bool;

    /// The key of the mark, an associated object (the window itself, not retained), which goes
    /// with the window.
    static MARK: u8 = 0;
    /// Each patched class's own implementation, by the class's and the selector's addresses.
    static ORIGINAL: Mutex<Option<HashMap<(usize, usize), usize>>> = Mutex::new(None);

    fn mark_key() -> *const std::ffi::c_void {
        &MARK as *const u8 as *const std::ffi::c_void
    }

    unsafe extern "C-unwind" fn can_become(this: *mut AnyObject, sel: Sel) -> Bool {
        // SAFETY: AppKit asks a live window, on the main thread.
        unsafe {
            let popup = || {
                let mask: objc2_app_kit::NSWindowStyleMask = objc2::msg_send![this, styleMask];
                mask.contains(objc2_app_kit::NSWindowStyleMask::NonactivatingPanel)
            };
            if !ffi::objc_getAssociatedObject(this, mark_key()).is_null() || (sel == sel!(canBecomeMainWindow) && popup()) {
                return Bool::NO;
            }
            // The original of the nearest patched class (a subclass, such as one KVO makes,
            // inherits the replacement).
            let original = ORIGINAL.lock().ok().and_then(|originals| {
                let originals = originals.as_ref()?;
                let mut class = ffi::object_getClass(this);
                while !class.is_null() {
                    if let Some(&imp) = originals.get(&(class as usize, sel.name().as_ptr() as usize)) {
                        return Some(imp);
                    }
                    class = ffi::class_getSuperclass(class);
                }
                None
            });
            match original {
                Some(imp) => std::mem::transmute::<usize, CanBecome>(imp)(this, sel),
                None => Bool::YES,
            }
        }
    }

    pub(super) fn mark(window: *mut AnyObject) {
        // SAFETY: a live window, on the main thread; the replacement keeps the methods'
        // signature (their type encoding is the originals').
        unsafe {
            ffi::objc_setAssociatedObject(window, mark_key(), window, ffi::OBJC_ASSOCIATION_ASSIGN);
            patch(ffi::object_getClass(window) as *mut AnyClass);
        }
    }

    /// Patches GPUI's panel class, before a popup opens: opening it makes it the main window.
    pub(super) fn patch_panels() {
        if let Some(class) = AnyClass::get(c"GPUIPanel") {
            // SAFETY: as in `mark`.
            unsafe { patch(class as *const AnyClass as *mut AnyClass) }
        }
    }

    /// Replaces `class`'s `canBecomeKeyWindow` and `canBecomeMainWindow`, once.
    unsafe fn patch(class: *mut AnyClass) {
        // SAFETY: the caller's.
        unsafe {
            let replacement: Imp = std::mem::transmute::<CanBecome, Imp>(can_become);
            let Ok(mut originals) = ORIGINAL.lock() else { return };
            let originals = originals.get_or_insert_with(HashMap::new);
            for sel in [sel!(canBecomeKeyWindow), sel!(canBecomeMainWindow)] {
                let key = (class as usize, sel.name().as_ptr() as usize);
                if originals.contains_key(&key) {
                    continue;
                }
                let method = ffi::class_getInstanceMethod(class, sel);
                let Some(original) = ffi::method_getImplementation(method) else { continue };
                // An inherited replacement already goes through the superclass's original.
                if original as usize != replacement as usize {
                    originals.insert(key, original as usize);
                    ffi::class_replaceMethod(class, sel, replacement, ffi::method_getTypeEncoding(method));
                }
            }
        }
    }
}

#[cfg(target_os = "macos")]
impl Platform {
    fn new(source: &Window, cx: &App) -> Option<Self> {
        matches!(raw(source)?, RawWindowHandle::AppKit(_))
            .then(|| Self { executor: cx.foreground_executor().clone(), pending: Default::default() })
    }
    fn view(window: &Window) -> Option<&objc2_app_kit::NSView> {
        let RawWindowHandle::AppKit(handle) = raw(window)? else { return None };
        // SAFETY: GPUI owns this live NSView for the window borrow. All window
        // callbacks run on AppKit's main thread.
        Some(unsafe { handle.ns_view.cast().as_ref() })
    }
    fn screen(source: &Window, origin: Point<Pixels>) -> Option<Point<Pixels>> {
        let view = Self::view(source)?;
        let origin = crate::ide_scale::to_screen(origin);
        let y = f64::from(f32::from(origin.y));
        let p =
            objc2_foundation::NSPoint::new(f32::from(origin.x) as f64, if view.isFlipped() { y } else { view.bounds().size.height - y });
        let p = view.window()?.convertPointToScreen(view.convertPoint_toView(p, None));
        Some(point(px(p.x as f32), px(p.y as f32)))
    }
    fn place(&self, window: &Window, bounds: Bounds<Pixels>, init: Option<DragLook>) {
        let Some(native) = Self::view(window).and_then(|v| v.window()) else { return };
        if let Some(look) = init {
            native.setIgnoresMouseEvents(true);
            // Apply the alpha once to the composited image, including text.
            native.setAlphaValue(look.opacity.into());
        }
        self.queue_move(bounds, move |bounds| {
            use objc2_foundation::{NSPoint, NSRect, NSSize};
            if let Some(look) = init {
                // DragImageDialog is undecorated. GPUI uses Titled even for
                // titlebar: None, so AppKit otherwise clips the themed corners
                // again with its larger panel radius.
                use objc2_app_kit::NSWindowStyleMask;
                native.setStyleMask(NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel);
                native.setBackgroundColor(Some(&objc2_app_kit::NSColor::clearColor()));
                native.setOpaque(false);
                native.setHasShadow(look.shadow);
                native.invalidateShadow();
            }
            let top = NSPoint::new(f32::from(bounds.origin.x) as f64, f32::from(bounds.origin.y) as f64);
            let size = bounds.size.map(|value| (f32::from(value) * crate::ide_scale::factor()).ceil() as f64);
            let size = NSSize::new(size.width, size.height);
            if native.frame().size == size {
                native.setFrameTopLeftPoint(top)
            } else {
                native.setFrame_display(NSRect::new(NSPoint::new(top.x, top.y - size.height), size), true);
            }
        });
    }
}

#[cfg(target_os = "windows")]
impl Platform {
    fn new(source: &Window, cx: &App) -> Option<Self> {
        matches!(raw(source)?, RawWindowHandle::Win32(_))
            .then(|| Self { executor: cx.foreground_executor().clone(), pending: Default::default() })
    }
    fn screen(source: &Window, origin: Point<Pixels>) -> Option<Point<Pixels>> {
        let RawWindowHandle::Win32(h) = raw(source)? else { return None };
        let scale = source.scale_factor();
        let mut p = windows_sys::Win32::Foundation::POINT {
            x: (f32::from(origin.x) * scale).round() as i32,
            y: (f32::from(origin.y) * scale).round() as i32,
        };
        // SAFETY: the HWND is borrowed from the live source window and p is writable.
        let ok = unsafe { windows_sys::Win32::Graphics::Gdi::ClientToScreen(h.hwnd.get() as _, &mut p) };
        (ok != 0).then(|| point(px(p.x as f32), px(p.y as f32)))
    }
    fn place(&self, window: &Window, bounds: Bounds<Pixels>, init: Option<DragLook>) {
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        let Some(RawWindowHandle::Win32(h)) = raw(window) else { return };
        let hwnd = h.hwnd.get() as _;
        // SAFETY: the borrowed popup HWND is valid for this UI-thread callback.
        unsafe {
            if init.is_some() {
                let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
                SetWindowLongW(hwnd, GWL_EXSTYLE, (style | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_LAYERED) as i32);
                SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA);
            }
        }
        let scale = window.scale_factor();
        self.queue_move(bounds, move |bounds| {
            let origin = bounds.origin;
            // SAFETY: queued moves are discarded with the drag. Check the HWND
            // in case the platform has already destroyed the popup.
            unsafe {
                if IsWindow(hwnd) != 0 {
                    SetWindowPos(
                        hwnd,
                        HWND_TOPMOST,
                        f32::from(origin.x) as i32,
                        f32::from(origin.y) as i32,
                        (f32::from(bounds.size.width) * scale).round() as i32,
                        (f32::from(bounds.size.height) * scale).round() as i32,
                        SWP_NOACTIVATE,
                    );
                }
            }
        });
    }
}

#[cfg(target_os = "linux")]
impl Platform {
    fn new(source: &Window, _: &App) -> Option<Self> {
        let RawWindowHandle::Xcb(_) = raw(source)? else { return None };
        let (connection, _) = x11rb::connect(None).ok()?;
        Some(Self { connection })
    }
    fn screen(source: &Window, origin: Point<Pixels>) -> Option<Point<Pixels>> {
        Some((source.bounds().origin + origin) * source.scale_factor())
    }
    fn place(&self, window: &Window, bounds: Bounds<Pixels>, init: Option<DragLook>) {
        let Some(RawWindowHandle::Xcb(h)) = raw(window) else { return };
        let id = h.window.get();
        if init.is_some() {
            let_mouse_through(&self.connection, id);
        }
        let size = bounds.size.map(|side| side * window.scale_factor());
        configure(&self.connection, id, Bounds::new(bounds.origin, size));
    }
}

/// Leaves an X11 window no part that takes the mouse.
#[cfg(target_os = "linux")]
fn let_mouse_through(connection: &x11rb::rust_connection::RustConnection, window: u32) {
    use x11rb::{
        connection::Connection,
        protocol::{
            shape::{ConnectionExt as _, SK, SO},
            xproto::ClipOrdering,
        },
    };
    let _ = connection.shape_rectangles(SO::SET, SK::INPUT, ClipOrdering::UNSORTED, window, 0, 0, &[]);
    let _ = connection.flush();
}

/// Moves an X11 window to `bounds`, in its own units.
#[cfg(target_os = "linux")]
fn configure(connection: &x11rb::rust_connection::RustConnection, window: u32, bounds: Bounds<Pixels>) {
    use x11rb::{
        connection::Connection,
        protocol::xproto::{ConfigureWindowAux, ConnectionExt as _},
    };
    let bounds = bounds.map(|value| f32::from(value).round());
    let bounds = ConfigureWindowAux::new()
        .x(bounds.origin.x as i32)
        .y(bounds.origin.y as i32)
        .width(bounds.size.width.max(1.) as u32)
        .height(bounds.size.height.max(1.) as u32);
    let _ = connection.configure_window(window, &bounds);
    let _ = connection.flush();
}

/// Moves a window to `bounds` on the screen, if it is one of X11's.
#[cfg(target_os = "linux")]
pub(crate) fn place_x11_window(window: &Window, bounds: Bounds<Pixels>) -> bool {
    let Some(RawWindowHandle::Xcb(handle)) = raw(window) else { return false };
    let scale = window.scale_factor();
    with_x11(|connection| configure(connection, handle.window.get(), bounds.map(|value| value * scale)));
    true
}

/// Moves a window to `origin` on the screen, in the screen's own pixels, if it is one of X11's.
#[cfg(target_os = "linux")]
pub fn move_x11_window(window: &dyn HasWindowHandle, origin: Point<f32>) -> bool {
    use x11rb::{
        connection::Connection,
        protocol::xproto::{ConfigureWindowAux, ConnectionExt as _},
    };
    let Ok(RawWindowHandle::Xcb(handle)) = window.window_handle().map(|handle| handle.as_raw()) else { return false };
    with_x11(|connection| {
        let place = ConfigureWindowAux::new().x(origin.x.round() as i32).y(origin.y.round() as i32);
        let _ = connection.configure_window(handle.window.get(), &place);
        let _ = connection.flush();
    });
    true
}

/// Acts on the X server through a connection that is kept.
#[cfg(target_os = "linux")]
fn with_x11(act: impl FnOnce(&x11rb::rust_connection::RustConnection)) {
    thread_local! {
        static CONNECTION: Option<x11rb::rust_connection::RustConnection> = x11rb::connect(None).ok().map(|(connection, _)| connection);
    }
    CONNECTION.with(|connection| {
        if let Some(connection) = connection {
            act(connection);
        }
    });
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub(crate) fn place_x11_window(_: &Window, _: Bounds<Pixels>) -> bool {
    false
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
impl Platform {
    fn new(_: &Window, _: &App) -> Option<Self> {
        None
    }
    fn screen(_: &Window, _: Point<Pixels>) -> Option<Point<Pixels>> {
        None
    }
    fn place(&self, _: &Window, _: Bounds<Pixels>, _: bool) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::size;
    #[test]
    fn oversized_editor_fits_the_destination_including_its_frame() {
        let work = Bounds::new(point(px(0.), px(32.)), size(px(1200.), px(800.)));
        let result = fit_drop(point(px(1190.), px(820.)), size(px(2000.), px(1100.)), work, px(24.));
        assert_eq!(result.origin, work.origin);
        assert_eq!(result.size, size(px(1200.), px(776.)));
    }

    #[test]
    fn smaller_editor_keeps_its_size_on_a_negative_origin_display() {
        let work = Bounds::new(point(px(-1500.), px(-30.)), size(px(1500.), px(1000.)));
        let preferred = size(px(650.), px(400.));
        let result = fit_drop(point(px(-20.), px(0.)), preferred, work, px(0.));
        assert_eq!(result.origin, point(px(-650.), px(-30.)));
        assert_eq!(result.size, preferred);
    }

    #[test]
    fn inline_drag_tracks_the_cursor_and_stays_in_the_viewport() {
        let viewport = size(px(800.), px(600.));
        let anchor = point(px(83.), px(20.));
        let label = size(px(113.), px(41.));
        let position = |x, y| {
            let p = point(px(x), px(y));
            p - anchor + inline_offset(p, anchor, label, viewport)
        };
        assert_eq!(position(300., 200.), point(px(244.), px(180.)));
        assert_eq!(position(-20., -50.), point(px(0.), px(0.)));
        assert_eq!(position(900., 650.), point(px(687.), px(559.)));
        assert_eq!(inline_offset(anchor, anchor, label, size(px(10.), px(10.))), point(px(0.), px(0.)));
    }
}
