//! Each system's way of reading the screen, and of a pointer that is a picture.

use std::future::Future;
use std::rc::Rc;

use gpui::{BackgroundExecutor, Window};
use jolt_theme::Color;

use super::{Picture, Screen};

/// The screen that `owner` is on; none where no program may read it.
pub(super) fn of(owner: &Window) -> Option<Rc<dyn Screen>> {
    platform::Native::new(owner).map(|screen| Rc::new(screen) as Rc<dyn Screen>)
}

/// Lets the user pick a color with the desktop's pipette.
#[cfg(target_os = "linux")]
pub(super) fn pick_by_the_desktop(executor: &BackgroundExecutor) -> impl Future<Output = Option<Color>> + use<> {
    executor.spawn(async {
        let picked = async { ashpd::desktop::Color::pick().send().await?.response() }.await;
        match picked {
            Ok(color) => {
                let channel = |value: f64| (value.clamp(0., 1.) * 255.).round() as u8;
                Some(Color::rgb(channel(color.red()), channel(color.green()), channel(color.blue())))
            }
            Err(error) => {
                log::warn!("The desktop picked no color: {error}");
                None
            }
        }
    })
}

#[cfg(not(target_os = "linux"))]
pub(super) fn pick_by_the_desktop(_: &BackgroundExecutor) -> impl Future<Output = Option<Color>> + use<> {
    std::future::ready(None)
}

#[cfg(target_os = "macos")]
mod platform {
    use std::cell::RefCell;
    use std::ffi::{CStr, c_char, c_void};
    use std::sync::OnceLock;

    use gpui::{App, Window};
    use objc2::AnyThread as _;
    use objc2::rc::Retained;
    use objc2_app_kit::{NSCursor, NSImage, NSScreen};
    use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
    use objc2_core_graphics::{
        CGBitmapContextCreate, CGBitmapContextCreateImage, CGColorSpace, CGContext, CGEvent, CGImage, CGImageAlphaInfo,
        CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess, CGWindowImageOption, CGWindowListOption, kCGColorSpaceSRGB,
    };
    use objc2_foundation::{NSPoint, NSSize};

    use super::*;

    type CreateImage =
        unsafe extern "C-unwind" fn(CGRect, CGWindowListOption, u32, CGWindowImageOption) -> Option<std::ptr::NonNull<CGImage>>;

    /// `CGWindowListCreateImage`. Apple's newer interfaces only answer later, and this one may be gone from a system to come, so it
    /// is looked up rather than linked.
    fn create_image() -> Option<CreateImage> {
        unsafe extern "C" {
            fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
        }
        /// `RTLD_DEFAULT`.
        const DEFAULT: isize = -2;
        const NAME: &CStr = c"CGWindowListCreateImage";
        static FOUND: OnceLock<Option<CreateImage>> = OnceLock::new();
        *FOUND.get_or_init(|| {
            // SAFETY: the function has this signature wherever there is one with its name.
            unsafe {
                let found = dlsym(DEFAULT as *mut c_void, NAME.as_ptr());
                (!found.is_null()).then(|| std::mem::transmute::<*mut c_void, CreateImage>(found))
            }
        })
    }

    #[derive(Default)]
    pub(super) struct Native {
        shown: RefCell<Option<Retained<NSCursor>>>,
    }

    /// Draws into a square of sRGB pixels, `r`, `g`, `b` and `a` from the top left.
    fn context(pixels: &mut [u8], side: usize) -> Option<CFRetained<CGContext>> {
        assert_eq!(pixels.len(), side * side * 4);
        // SAFETY: the pixels are writable, have the size given, and stay for as long as the caller draws.
        unsafe {
            let space = CGColorSpace::with_name(Some(kCGColorSpaceSRGB))?;
            let pixels = pixels.as_mut_ptr().cast();
            CGBitmapContextCreate(pixels, side, side, 8, side * 4, Some(&space), CGImageAlphaInfo::PremultipliedLast.0)
        }
    }

    impl Native {
        pub fn new(owner: &Window) -> Option<Self> {
            crate::drag_image::native_window(owner)?;
            // Without the permission only this program's own windows and the desktop's picture can be seen. The system asks for it
            // once.
            if !CGPreflightScreenCaptureAccess() {
                CGRequestScreenCaptureAccess();
            }
            Some(Self::default())
        }
    }

    impl Screen for Native {
        fn best_side(&self, preferred: usize) -> usize {
            preferred
        }

        fn pointer(&self) -> Option<(i32, i32)> {
            let event = CGEvent::new(None)?;
            let place = CGEvent::location(Some(&event));
            Some((place.x.floor() as i32, place.y.floor() as i32))
        }

        fn colors(&self, left: i32, top: i32, side: usize) -> Option<Vec<Color>> {
            let part = CGRect::new(CGPoint::new(left.into(), top.into()), CGSize::new(side as f64, side as f64));
            let (windows, options) = (CGWindowListOption::OptionOnScreenOnly, CGWindowImageOption::NominalResolution);
            // SAFETY: the image is the caller's own (the function's name has "Create" in it).
            let image = unsafe { create_image()?(part, windows, 0, options).map(|image| CFRetained::from_raw(image)) }?;
            let mut pixels = vec![0; side * side * 4];
            let context = context(&mut pixels, side)?;
            let whole = CGRect::new(CGPoint::new(0., 0.), CGSize::new(side as f64, side as f64));
            CGContext::draw_image(Some(&context), whole, Some(&image));
            CGContext::flush(Some(&context));
            drop(context);
            Some(pixels.chunks_exact(4).map(|pixel| Color::rgb(pixel[0], pixel[1], pixel[2])).collect())
        }

        fn prepare(&self, window: &Window, cx: &App) {
            crate::drag_image::make_popup(window, None, false, false, cx);
            // The window's view would put its own pointer back.
            if let Some(native) = crate::drag_image::native_window(window) {
                native.disableCursorRects();
            }
        }

        /// Covers the whole display that the pointer is on, as the window can't be seen: whenever one moves under the pointer AppKit
        /// puts the arrow back, which would flicker.
        fn follow(&self, window: &Window, (x, y): (i32, i32), _: usize, cx: &App) {
            let Some(native) = crate::drag_image::native_window(window) else { return };
            // SAFETY: gpui's windows live on the main thread.
            let main = unsafe { objc2::MainThreadMarker::new_unchecked() };
            let displays = NSScreen::screens(main);
            // AppKit counts from the bottom of the first display.
            let Some(height) = displays.firstObject().map(|first| first.frame().size.height) else { return };
            let (x, y) = (f64::from(x) + 0.5, height - f64::from(y) - 0.5);
            let under = displays.iter().map(|display| display.frame()).find(|frame| {
                (frame.origin.x..frame.origin.x + frame.size.width).contains(&x)
                    && (frame.origin.y..frame.origin.y + frame.size.height).contains(&y)
            });
            if let Some(frame) = under.filter(|frame| *frame != native.frame()) {
                // AppKit calls back into gpui, which must have let go of the window.
                cx.foreground_executor().spawn(async move { native.setFrame_display(frame, false) }).detach();
            }
            // The arrow is back after that, and after coming from another window.
            if let Some(shown) = self.shown.borrow().as_ref().filter(|shown| **shown != NSCursor::currentCursor()) {
                shown.set();
            }
        }

        fn show(&self, _: &Window, picture: &Picture) {
            let side = picture.side;
            let mut pixels: Vec<u8> = picture.pixels.iter().flat_map(|color| [color.r, color.g, color.b, color.a]).collect();
            let image = context(&mut pixels, side).and_then(|context| CGBitmapContextCreateImage(Some(&context)));
            let Some(image) = image else { return };
            let image = NSImage::initWithCGImage_size(NSImage::alloc(), &image, NSSize::new(side as f64, side as f64));
            let hot_spot = NSPoint::new(picture.hot_spot as f64, picture.hot_spot as f64);
            let cursor = NSCursor::initWithImage_hotSpot(NSCursor::alloc(), &image, hot_spot);
            cursor.set();
            self.shown.replace(Some(cursor));
        }
    }

    impl Drop for Native {
        fn drop(&mut self) {
            if self.shown.take().is_some() {
                NSCursor::arrowCursor().set();
            }
        }
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;

    use gpui::{App, Window};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    use super::*;

    type WindowProcedure = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

    thread_local! {
        /// The windows with a pointer of their own: it, and the procedure they had.
        static POINTERS: RefCell<HashMap<isize, (HCURSOR, WindowProcedure)>> = RefCell::default();
    }

    #[derive(Default)]
    pub(super) struct Native {
        window: Cell<Option<isize>>,
    }

    /// Answers which pointer to show, and leaves everything else to the window's own procedure.
    unsafe extern "system" fn with_pointer(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        let Some((cursor, own)) = POINTERS.with_borrow(|pointers| pointers.get(&(window as isize)).copied()) else {
            // SAFETY: passes on what was given.
            return unsafe { DefWindowProcW(window, message, wparam, lparam) };
        };
        if message == WM_SETCURSOR && (lparam as u32 & 0xFFFF) == HTCLIENT {
            // SAFETY: the pointer lives for as long as it is in the map.
            unsafe { SetCursor(cursor) };
            return 1;
        }
        if message == WM_NCDESTROY {
            POINTERS.with_borrow_mut(|pointers| pointers.remove(&(window as isize)));
            // SAFETY: nothing shows it any more.
            unsafe { DestroyCursor(cursor) };
        }
        // SAFETY: the procedure is the one the window had before this one.
        unsafe { CallWindowProcW(Some(own), window, message, wparam, lparam) }
    }

    /// A top-down picture of 32 bits a pixel.
    fn layout(side: usize) -> BITMAPINFO {
        let mut info = BITMAPINFO::default();
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: side as i32,
            biHeight: -(side as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        };
        info
    }

    fn cursor(picture: &Picture) -> Option<HCURSOR> {
        let side = picture.side;
        let pixels: Vec<u32> = picture.pixels.iter().map(|color| u32::from_be_bytes([color.a, color.r, color.g, color.b])).collect();
        // SAFETY: the pixels have the size that the layout says, and the bitmaps are let go of once the pointer has its copies.
        unsafe {
            let mut bits = std::ptr::null_mut();
            let colors = CreateDIBSection(std::ptr::null_mut(), &layout(side), DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            if colors.is_null() || bits.is_null() {
                return None;
            }
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast::<u32>(), pixels.len());
            // One bit a pixel, in rows of whole words. The colors' own opacity counts instead.
            let mask = vec![0u8; side.div_ceil(16) * 2 * side];
            let mask = CreateBitmap(side as i32, side as i32, 1, 1, mask.as_ptr().cast());
            let hot_spot = picture.hot_spot as u32;
            let info = ICONINFO { fIcon: 0, xHotspot: hot_spot, yHotspot: hot_spot, hbmMask: mask, hbmColor: colors };
            let cursor = CreateIconIndirect(&info);
            DeleteObject(mask);
            DeleteObject(colors);
            (!cursor.is_null()).then_some(cursor)
        }
    }

    impl Native {
        pub fn new(owner: &Window) -> Option<Self> {
            crate::drag_image::native_window(owner).map(|_| Self::default())
        }
    }

    impl Screen for Native {
        fn best_side(&self, _: usize) -> usize {
            // `WToolkit.getBestCursorSize` has one answer, whatever is asked for.
            // SAFETY: only asks.
            let side = unsafe { GetSystemMetrics(SM_CXCURSOR) };
            if side > 0 { side as usize } else { 32 }
        }

        fn pointer(&self) -> Option<(i32, i32)> {
            let mut place = POINT { x: 0, y: 0 };
            // SAFETY: the place is writable.
            (unsafe { GetCursorPos(&mut place) } != 0).then_some((place.x, place.y))
        }

        fn colors(&self, left: i32, top: i32, side: usize) -> Option<Vec<Color>> {
            let mut pixels = vec![0u32; side * side];
            let size = side as i32;
            // SAFETY: everything that is made is let go of, in the order that needs, and the pixels have the size asked for.
            let read = unsafe {
                let screen = GetDC(std::ptr::null_mut());
                let memory = CreateCompatibleDC(screen);
                let copy = CreateCompatibleBitmap(screen, size, size);
                let before = SelectObject(memory, copy);
                let copied = BitBlt(memory, 0, 0, size, size, screen, left, top, SRCCOPY) != 0;
                SelectObject(memory, before);
                let rows = GetDIBits(memory, copy, 0, side as u32, pixels.as_mut_ptr().cast(), &mut layout(side), DIB_RGB_COLORS);
                DeleteObject(copy);
                DeleteDC(memory);
                ReleaseDC(std::ptr::null_mut(), screen);
                copied && rows == size
            };
            read.then(|| pixels.into_iter().map(Color::from_rgb).collect())
        }

        fn follow(&self, window: &Window, (x, y): (i32, i32), side: usize, cx: &App) {
            let Some(hwnd) = crate::drag_image::native_window(window) else { return };
            self.window.set(Some(hwnd));
            let side = side as i32;
            // The window's procedure calls back into gpui, which must have let go of the window.
            let place = async move {
                // SAFETY: the window is checked, as it may have closed since.
                unsafe {
                    if IsWindow(hwnd as _) != 0 {
                        SetWindowPos(hwnd as _, HWND_TOPMOST, x - side / 2, y - side / 2, side, side, SWP_NOACTIVATE);
                    }
                }
            };
            cx.foreground_executor().spawn(place).detach();
        }

        fn show(&self, window: &Window, picture: &Picture) {
            let Some(hwnd) = crate::drag_image::native_window(window) else { return };
            let Some(cursor) = cursor(picture) else { return };
            let before = POINTERS.with_borrow_mut(|pointers| match pointers.get_mut(&hwnd) {
                Some((shown, _)) => Some(std::mem::replace(shown, cursor)),
                None => {
                    // SAFETY: the window is open and of this thread, and what it has there is a window procedure.
                    unsafe {
                        let own = SetWindowLongPtrW(hwnd as _, GWLP_WNDPROC, with_pointer as *const () as isize);
                        if own != 0 {
                            pointers.insert(hwnd, (cursor, std::mem::transmute::<isize, WindowProcedure>(own)));
                        }
                    }
                    None
                }
            });
            // SAFETY: the new pointer is in the map, and takes the place of the one before.
            unsafe {
                SetCursor(cursor);
                if let Some(before) = before {
                    DestroyCursor(before);
                }
            }
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::cell::Cell;

    use gpui::{App, Window};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use x11rb::connection::Connection as _;
    use x11rb::protocol::render::{ConnectionExt as _, CreatePictureAux, PictType};
    use x11rb::protocol::xproto::{
        ChangeWindowAttributesAux, ConfigureWindowAux, ConnectionExt as _, CreateGCAux, ImageFormat, ImageOrder, InputFocus, QueryShapeOf,
        StackMode,
    };
    use x11rb::rust_connection::RustConnection;

    use super::*;

    /// Opaque pictures have their colors in these bits.
    const DEPTH: u8 = 32;

    pub(super) struct Native {
        connection: RustConnection,
        root: u32,
        size: (i32, i32),
        /// The last side asked for, and the best one instead of it.
        best_side: Cell<Option<(usize, usize)>>,
        focused: Cell<bool>,
    }

    fn id(window: &Window) -> Option<u32> {
        match HasWindowHandle::window_handle(window).ok()?.as_raw() {
            RawWindowHandle::Xcb(handle) => Some(handle.window.get()),
            _ => None,
        }
    }

    impl Native {
        /// None on Wayland, whose windows neither know where they are nor see others. X11 on a Wayland desktop only sees its own.
        pub fn new(owner: &Window) -> Option<Self> {
            id(owner)?;
            if gpui::GraphicalEnvironment::detect().wayland_display.is_some_and(|display| !display.is_empty()) {
                return None;
            }
            let (connection, screen) = x11rb::connect(None).ok()?;
            let screen = connection.setup().roots.get(screen)?;
            let (root, size) = (screen.root, (screen.width_in_pixels.into(), screen.height_in_pixels.into()));
            Some(Self { connection, root, size, best_side: Cell::new(None), focused: Cell::new(false) })
        }

        fn set_cursor(&self, window: u32, picture: &Picture) -> Result<(), Box<dyn std::error::Error>> {
            let connection = &self.connection;
            let side = picture.side as u16;
            let formats = connection.render_query_pict_formats()?.reply()?.formats;
            let format = formats.into_iter().find(|format| {
                let direct = format.direct;
                format.type_ == PictType::DIRECT
                    && format.depth == DEPTH
                    && (direct.alpha_shift, direct.red_shift, direct.green_shift, direct.blue_shift) == (24, 16, 8, 0)
            });
            let format = format.ok_or("no pictures with an opacity")?.id;
            let big_endian = connection.setup().image_byte_order == ImageOrder::MSB_FIRST;
            let pixel = |color: &Color| {
                let pixel = u32::from_be_bytes([color.a, color.r, color.g, color.b]);
                if big_endian { pixel.to_be_bytes() } else { pixel.to_le_bytes() }
            };
            let pixels: Vec<u8> = picture.pixels.iter().flat_map(pixel).collect();
            let (pixmap, context, drawn, cursor) =
                (connection.generate_id()?, connection.generate_id()?, connection.generate_id()?, connection.generate_id()?);
            connection.create_pixmap(DEPTH, pixmap, self.root, side, side)?;
            connection.create_gc(context, pixmap, &CreateGCAux::new())?;
            connection.put_image(ImageFormat::Z_PIXMAP, pixmap, context, side, side, 0, 0, 0, DEPTH, &pixels)?;
            connection.render_create_picture(drawn, pixmap, format, &CreatePictureAux::new())?;
            connection.render_create_cursor(cursor, drawn, picture.hot_spot as u16, picture.hot_spot as u16)?;
            connection.change_window_attributes(window, &ChangeWindowAttributesAux::new().cursor(cursor))?;
            // The window keeps the cursor.
            connection.free_cursor(cursor)?;
            connection.render_free_picture(drawn)?;
            connection.free_gc(context)?;
            connection.free_pixmap(pixmap)?;
            connection.flush()?;
            Ok(())
        }
    }

    impl Screen for Native {
        fn best_side(&self, preferred: usize) -> usize {
            if let Some((_, best)) = self.best_side.get().filter(|(asked, _)| *asked == preferred) {
                return best;
            }
            let side = preferred as u16;
            let best = self.connection.query_best_size(QueryShapeOf::LARGEST_CURSOR, self.root, side, side).ok();
            let best = best.and_then(|best| best.reply().ok());
            let best = best.map(|best| usize::from(best.width.min(best.height))).filter(|best| *best > 0).unwrap_or(preferred);
            self.best_side.set(Some((preferred, best)));
            best
        }

        fn pointer(&self) -> Option<(i32, i32)> {
            let pointer = self.connection.query_pointer(self.root).ok()?.reply().ok()?;
            Some((pointer.root_x.into(), pointer.root_y.into()))
        }

        fn colors(&self, left: i32, top: i32, side: usize) -> Option<Vec<Color>> {
            // Only what is on the screen can be asked for. The rest stays black.
            let (from_x, from_y) = (left.max(0), top.max(0));
            let (to_x, to_y) = ((left + side as i32).min(self.size.0), (top + side as i32).min(self.size.1));
            let (width, height) = (u16::try_from(to_x - from_x).ok()?, u16::try_from(to_y - from_y).ok()?);
            let image = self.connection.get_image(ImageFormat::Z_PIXMAP, self.root, from_x as i16, from_y as i16, width, height, !0);
            let image = image.ok()?.reply().ok()?;
            let setup = self.connection.setup();
            let visual = setup.roots.iter().flat_map(|screen| &screen.allowed_depths).flat_map(|depth| &depth.visuals);
            let visual = visual.clone().find(|visual| visual.visual_id == image.visual)?;
            let bytes = usize::from(setup.pixmap_formats.iter().find(|format| format.depth == image.depth)?.bits_per_pixel) / 8;
            if bytes != 4 || image.data.len() < usize::from(width) * usize::from(height) * bytes {
                return None;
            }
            let big_endian = setup.image_byte_order == ImageOrder::MSB_FIRST;
            // Eight bits a color, or ten of which the highest count.
            let channel = |pixel: u32, mask: u32| {
                let bits = mask.count_ones();
                ((pixel & mask) >> mask.trailing_zeros() >> bits.saturating_sub(8)) as u8
            };
            let mut colors = vec![Color::BLACK; side * side];
            for (index, pixel) in image.data.chunks_exact(bytes).take(usize::from(width) * usize::from(height)).enumerate() {
                let pixel: [u8; 4] = pixel.try_into().ok()?;
                let pixel = if big_endian { u32::from_be_bytes(pixel) } else { u32::from_le_bytes(pixel) };
                let color =
                    Color::rgb(channel(pixel, visual.red_mask), channel(pixel, visual.green_mask), channel(pixel, visual.blue_mask));
                let (x, y) = (index % usize::from(width), index / usize::from(width));
                colors[(y + (from_y - top) as usize) * side + x + (from_x - left) as usize] = color;
            }
            Some(colors)
        }

        fn follow(&self, window: &Window, (x, y): (i32, i32), side: usize, _: &App) {
            let Some(id) = id(window) else { return };
            let half = side as i32 / 2;
            let place =
                ConfigureWindowAux::new().x(x - half).y(y - half).width(side as u32).height(side as u32).stack_mode(StackMode::ABOVE);
            let _ = self.connection.configure_window(id, &place);
            // The window manager leaves popups alone, their focus too.
            if !self.focused.replace(true) {
                let _ = self.connection.set_input_focus(InputFocus::PARENT, id, x11rb::CURRENT_TIME);
            }
            let _ = self.connection.flush();
        }

        fn show(&self, window: &Window, picture: &Picture) {
            if let Some(id) = id(window)
                && let Err(error) = self.set_cursor(id, picture)
            {
                log::warn!("Could not show the pipette: {error}");
            }
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
mod platform {
    use super::*;

    pub(super) struct Native;

    impl Native {
        pub fn new(_: &Window) -> Option<Self> {
            None
        }
    }

    impl Screen for Native {
        fn best_side(&self, preferred: usize) -> usize {
            preferred
        }

        fn pointer(&self) -> Option<(i32, i32)> {
            None
        }

        fn colors(&self, _: i32, _: i32, _: usize) -> Option<Vec<Color>> {
            None
        }
    }
}
