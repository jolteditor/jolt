// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ui/WindowMouseListenerSupport.kt
// - platform/platform-impl/src/com/intellij/ui/WindowMouseListener.java
// - platform/platform-impl/src/com/intellij/ui/WindowMoveListener.java
// - platform/platform-impl/src/com/intellij/ui/WindowResizeListener.java
// - platform/platform-impl/src/com/intellij/ui/WindowResizeListenerEx.kt

//! Moving and resizing an undecorated window by its content (`WindowMoveListener`,
//! `WindowResizeListenerEx`): a drag on a part nothing else takes moves it, and one from a zone
//! along its edges resizes it, no smaller than its minimum size.

use gpui::{
    App, Bounds, Context, CursorStyle, DispatchPhase, Entity, IntoElement, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    ResizeEdge, Size, Styled, Tiling, Window, canvas, point, px, size,
};

/// `WindowResizeListenerEx.defaultZone`: `popup.resize.zone.macos`, and that of Windows and X11.
const ZONE: f32 = if cfg!(target_os = "macos") { 8. } else { 4. };
/// `popup.resize.zone.wayland`.
const WAYLAND_ZONE: f32 = 8.;

/// Set while an event is handled that another window passed on ([`pass_on`]).
struct PassedOn;

impl gpui::Global for PassedOn {}

/// Handles in `window` an event of another one that continues it, as a cut-off item's hint does (`MouseEventAdapter.redispatch`). It
/// is meant for the content, so the zones along the window's edges leave it alone.
pub fn pass_on(event: gpui::PlatformInput, window: &mut Window, cx: &mut App) {
    cx.set_global(PassedOn);
    window.dispatch_event(event, cx);
    cx.remove_global::<PassedOn>();
}

fn zone(cx: &App) -> f32 {
    if cx.compositor_name() == "Wayland" { WAYLAND_ZONE } else { ZONE }
}

/// Moves or resizes a window with the mouse; the view owning the window keeps one.
#[derive(Default)]
pub struct WindowMouse {
    session: Option<Session>,
    /// The press a drag of the system's own starts from.
    press: Option<platform::Press>,
}

/// `WindowListenerSession`.
#[derive(Clone, Copy)]
struct Session {
    /// The edge resized, or none while the window moves.
    edge: Option<ResizeEdge>,
    /// Where the mouse went down and the window's bounds then, both on the screen.
    location: Point<f32>,
    bounds: Bounds<f32>,
}

impl WindowMouse {
    /// Whether it moves or resizes the window now.
    pub fn is_busy(&self) -> bool {
        self.session.is_some()
    }

    /// A press on a part of the window nothing else took: a drag from it moves the window
    /// (`WindowMoveListener.installTo`).
    pub fn press_to_move(&mut self, event: &MouseDownEvent, window: &Window, _: &mut Context<Self>) {
        self.start(None, event.position, window);
    }

    fn start(&mut self, edge: Option<ResizeEdge>, position: Point<Pixels>, window: &Window) {
        self.press = platform::press();
        self.session = platform::bounds(window).map(|bounds| {
            let location = self.press.as_ref().and_then(|_| platform::mouse_location()).unwrap_or_else(|| on_screen(bounds, position));
            Session { edge, location, bounds }
        });
    }

    /// `handleDragEvent`.
    fn drag(&mut self, position: Point<Pixels>, minimum: Size<f32>, window: &mut Window, cx: &App) {
        let Some(session) = self.session else { return };
        if session.edge.is_none() && platform::move_with_mouse(window, self.press.take()) {
            self.session = None;
            return;
        }
        let Some(current) = platform::bounds(window) else { return };
        // `event.locationOnScreen`: the position in the window is from when the event was made, and
        // the window may have moved since. GPUI also repeats the last position by itself once the
        // window has changed, which isn't the mouse moving.
        let location = match &self.press {
            Some(_) => match platform::mouse_location() {
                Some(location) => location,
                None => return,
            },
            None => on_screen(current, position),
        };
        let delta = location - session.location;
        let bounds = updated_bounds(session.bounds, session.edge, delta, minimum);
        if bounds != current {
            platform::set_bounds(window, bounds, cx);
        }
    }
}

/// A drag of a popup by its content (`WindowMoveListener`) whose owner puts it where it goes, along with others.
pub struct PopupDrag {
    press: Option<platform::Press>,
    /// Where the mouse went down on the screen, and the popup then.
    location: Point<f32>,
    origin: Point<Pixels>,
}

impl PopupDrag {
    /// A press at `position` in the popup's `window`, which is at `origin`.
    pub fn start(position: Point<Pixels>, origin: Point<Pixels>, window: &Window) -> Self {
        let press = platform::press();
        let location = press.as_ref().and_then(|_| platform::mouse_location()).unwrap_or_else(|| Self::location(position, origin, window));
        Self { press, location, origin }
    }

    fn location(position: Point<Pixels>, origin: Point<Pixels>, window: &Window) -> Point<f32> {
        platform::bounds(window).map_or_else(|| (origin + position).map(f32::from), |bounds| on_screen(bounds, position))
    }

    /// Where the popup goes for the mouse at `position` in its window, which is at `origin` now. As in [`WindowMouse::drag`], what the
    /// system tells of the mouse goes before the event.
    pub fn origin(&self, position: Point<Pixels>, origin: Point<Pixels>, window: &Window) -> Option<Point<Pixels>> {
        let location = match &self.press {
            Some(_) => platform::mouse_location()?,
            None => Self::location(position, origin, window),
        };
        Some(self.origin + (location - self.location).map(px))
    }
}

/// `Window.setMinimumSize`: makes a window smaller than `minimum` that large, its top left staying.
pub fn grow_to(minimum: Size<f32>, window: &mut Window, cx: &App) {
    let size = window.viewport_size().map(f32::from);
    if size.width >= minimum.width && size.height >= minimum.height {
        return;
    }
    let size = size.max(&minimum);
    match platform::bounds(window) {
        Some(bounds) => platform::set_bounds(window, Bounds::new(bounds.origin, size), cx),
        None => window.resize(size.map(px)),
    }
}

/// Moves a window that is at `from` to `to`, both as GPUI has them.
pub fn move_window(window: &mut Window, from: Bounds<Pixels>, to: Bounds<Pixels>, cx: &App) {
    match platform::bounds(window) {
        Some(bounds) => {
            let origin = bounds.origin + (to.origin - from.origin).map(f32::from);
            platform::set_bounds(window, Bounds::new(origin, to.size.map(f32::from)), cx)
        }
        None => window.resize(to.size),
    }
}

/// The zones along the window's edges, over its content (`IdeGlassPane.addMousePreprocessor`), and
/// the drags `mouse` has started. Goes last in the window's root, which must be positioned.
pub fn resize_zones(mouse: &Entity<WindowMouse>, minimum: Size<f32>) -> impl IntoElement + use<> {
    resize_zones_but(Tiling::default(), mouse, minimum)
}

/// [`resize_zones`] of a frame, whose `fixed` sides stay where they are: those that it is maximized to.
pub fn resize_zones_but(fixed: Tiling, mouse: &Entity<WindowMouse>, minimum: Size<f32>) -> impl IntoElement + use<> {
    let mouse = mouse.clone();
    canvas(
        move |bounds, window, cx| {
            zones(size(f32::from(bounds.size.width), f32::from(bounds.size.height)), zone(cx), fixed)
                .into_iter()
                .map(|(zone, edge)| (window.insert_hitbox(zone.map(px) + bounds.origin, gpui::HitboxBehavior::Normal), edge))
                .collect::<Vec<_>>()
        },
        move |bounds, zones, window, cx| {
            for (hitbox, edge) in &zones {
                window.set_cursor_style(cursor(*edge), hitbox);
            }
            if let Some(edge) = mouse.read(cx).session.and_then(|session| session.edge) {
                // `IdeGlassPaneUtil.overrideCursorInAllWindows`.
                window.set_window_cursor_style(cursor(edge));
            }
            // The glass pane sees the mouse before the content does.
            let pressed = mouse.clone();
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture || cx.has_global::<PassedOn>() {
                    return;
                }
                let position = event.position - bounds.origin;
                let size = size(f32::from(bounds.size.width), f32::from(bounds.size.height));
                pressed.update(cx, |mouse, _| mouse.session = None);
                let Some(edge) = edge_at(point(f32::from(position.x), f32::from(position.y)), size, zone(cx), fixed) else { return };
                cx.stop_propagation();
                window.prevent_default();
                if platform::resize_with_mouse(window, edge, cx) {
                    return;
                }
                pressed.update(cx, |mouse, _| mouse.start(Some(edge), event.position, window));
                window.refresh();
            });
            let dragged = mouse.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && dragged.read(cx).session.is_some() {
                    cx.stop_propagation();
                    if event.pressed_button.is_some() {
                        dragged.update(cx, |mouse, cx| mouse.drag(event.position, minimum, window, cx));
                    } else {
                        // The release went elsewhere.
                        dragged.update(cx, |mouse, _| mouse.session = None);
                    }
                }
            });
            window.on_mouse_event(move |_: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && mouse.update(cx, |mouse, _| mouse.session.take().is_some()) {
                    window.refresh();
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

fn on_screen(window: Bounds<f32>, position: Point<Pixels>) -> Point<f32> {
    window.origin + position.map(f32::from)
}

/// `WindowMouseListenerSupport.getResizeCursor`: an edge within the zone, and a corner along twice
/// its length.
fn edge_at(position: Point<f32>, size: Size<f32>, zone: f32, fixed: Tiling) -> Option<ResizeEdge> {
    let (left, top) = (position.x, position.y);
    let (right, bottom) = (size.width - left, size.height - top);
    if left < 0. || top < 0. || right < 0. || bottom < 0. {
        return None;
    }
    // `WindowResizeListener.getCursorType`.
    let distance = |distance: f32, fixed: bool| if fixed { f32::INFINITY } else { distance };
    let (left, right) = (distance(left, fixed.left), distance(right, fixed.right));
    let (top, bottom) = (distance(top, fixed.top), distance(bottom, fixed.bottom));
    if top < zone {
        return Some(if left < 2. * zone {
            ResizeEdge::TopLeft
        } else if right < 2. * zone {
            ResizeEdge::TopRight
        } else {
            ResizeEdge::Top
        });
    }
    if bottom < zone {
        return Some(if left < 2. * zone {
            ResizeEdge::BottomLeft
        } else if right < 2. * zone {
            ResizeEdge::BottomRight
        } else {
            ResizeEdge::Bottom
        });
    }
    if left < zone {
        return Some(if top < 2. * zone {
            ResizeEdge::TopLeft
        } else if bottom < 2. * zone {
            ResizeEdge::BottomLeft
        } else {
            ResizeEdge::Left
        });
    }
    if right < zone {
        return Some(if top < 2. * zone {
            ResizeEdge::TopRight
        } else if bottom < 2. * zone {
            ResizeEdge::BottomRight
        } else {
            ResizeEdge::Right
        });
    }
    None
}

/// [`edge_at`]'s areas, for the cursor.
fn zones(size: Size<f32>, zone: f32, fixed: Tiling) -> Vec<(Bounds<f32>, ResizeEdge)> {
    let (z, w, h) = (zone, size.width, size.height);
    let area = |x, y, width: f32, height: f32| Bounds::new(point(x, y), gpui::size(width.max(0.), height.max(0.)));
    [
        area(0., 0., 2. * z, z),
        area(2. * z, 0., w - 4. * z, z),
        area(w - 2. * z, 0., 2. * z, z),
        area(0., h - z, 2. * z, z),
        area(2. * z, h - z, w - 4. * z, z),
        area(w - 2. * z, h - z, 2. * z, z),
        area(0., z, z, z),
        area(0., 2. * z, z, h - 4. * z),
        area(0., h - 2. * z, z, z),
        area(w - z, z, z, z),
        area(w - z, 2. * z, z, h - 4. * z),
        area(w - z, h - 2. * z, z, z),
    ]
    .into_iter()
    .filter_map(|area| Some((area, edge_at(area.center(), size, zone, fixed)?)))
    .collect()
}

fn cursor(edge: ResizeEdge) -> CursorStyle {
    match edge {
        ResizeEdge::Top | ResizeEdge::Bottom => CursorStyle::ResizeUpDown,
        ResizeEdge::Left | ResizeEdge::Right => CursorStyle::ResizeLeftRight,
        ResizeEdge::TopLeft | ResizeEdge::BottomRight => CursorStyle::ResizeUpLeftDownRight,
        ResizeEdge::TopRight | ResizeEdge::BottomLeft => CursorStyle::ResizeUpRightDownLeft,
    }
}

/// `WindowMoveListener.updateBounds` and `WindowResizeListener.updateBounds`: `bounds` with the
/// mouse `delta` away from where it went down.
fn updated_bounds(mut bounds: Bounds<f32>, edge: Option<ResizeEdge>, delta: Point<f32>, minimum: Size<f32>) -> Bounds<f32> {
    use ResizeEdge::*;
    let Some(edge) = edge else {
        bounds.origin += delta;
        return bounds;
    };
    // `fixMinSize`.
    let grown = |delta: f32, value: f32, minimum: f32| delta.max(minimum - value);
    match edge {
        TopRight | Right | BottomRight => bounds.size.width += grown(delta.x, bounds.size.width, minimum.width),
        TopLeft | Left | BottomLeft => {
            let by = grown(-delta.x, bounds.size.width, minimum.width);
            bounds.origin.x -= by;
            bounds.size.width += by;
        }
        Top | Bottom => {}
    }
    match edge {
        BottomLeft | Bottom | BottomRight => bounds.size.height += grown(delta.y, bounds.size.height, minimum.height),
        TopLeft | Top | TopRight => {
            let by = grown(-delta.y, bounds.size.height, minimum.height);
            bounds.origin.y -= by;
            bounds.size.height += by;
        }
        Left | Right => {}
    }
    bounds
}

/// The window's bounds on the screen, from the top down, in its own coordinates' scale.
#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use objc2::{class, msg_send, rc::Retained, runtime::AnyObject};
    use objc2_core_graphics::CGEvent;
    use objc2_foundation::{NSPoint, NSRect, NSSize};

    pub(super) fn bounds(window: &Window) -> Option<Bounds<f32>> {
        let frame = crate::drag_image::native_window(window)?.frame();
        // AppKit's y goes up: a window's top, negated, goes down.
        let top = -(frame.origin.y + frame.size.height);
        let bounds = Bounds::new(point(frame.origin.x as f32, top as f32), size(frame.size.width as f32, frame.size.height as f32));
        Some(bounds.map(|value| value / crate::ide_scale::factor()))
    }

    pub(super) fn set_bounds(window: &mut Window, bounds: Bounds<f32>, cx: &App) {
        let Some(native) = crate::drag_image::native_window(window) else { return };
        let bounds = bounds.map(|value| value * crate::ide_scale::factor());
        // AppKit calls back into GPUI, which must have let go of the window.
        cx.foreground_executor()
            .spawn(async move {
                let size = NSSize::new(bounds.size.width.into(), bounds.size.height.into());
                let origin = NSPoint::new(bounds.origin.x.into(), -f64::from(bounds.origin.y) - size.height);
                native.setFrame_display(NSRect::new(origin, size), true);
            })
            .detach();
    }

    /// The mouse down event.
    pub(super) type Press = Retained<AnyObject>;

    /// `NSEventTypeLeftMouseDown` and `NSEventTypeLeftMouseDragged`.
    const LEFT_MOUSE_DOWN: usize = 1;
    const LEFT_MOUSE_DRAGGED: usize = 6;

    /// The event the application is handling, if it is a `kind`; none for the debug port's.
    fn current_event(kind: usize) -> Option<Retained<AnyObject>> {
        // SAFETY: the application's current event, on the AppKit main thread.
        unsafe {
            let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
            let event: Option<Retained<AnyObject>> = msg_send![app, currentEvent];
            event.filter(|event| {
                let own: usize = msg_send![&**event, type];
                own == kind
            })
        }
    }

    pub(super) fn press() -> Option<Press> {
        current_event(LEFT_MOUSE_DOWN)
    }

    /// Where the press or drag being handled was on the screen, from the top left.
    pub(super) fn mouse_location() -> Option<Point<f32>> {
        let event = current_event(LEFT_MOUSE_DOWN).or_else(|| current_event(LEFT_MOUSE_DRAGGED))?;
        // SAFETY: a method without arguments, on the AppKit main thread.
        let event: Option<Retained<CGEvent>> = unsafe { msg_send![&*event, CGEvent] };
        let location = CGEvent::location(event.as_deref());
        event.map(|_| point(location.x as f32, location.y as f32).map(|value| value / crate::ide_scale::factor()))
    }

    /// `JBR.getWindowMove().startMovingTogetherWithMouse`: the system moves the window, which it can
    /// for a drag of its own making, from where the mouse was pressed.
    pub(super) fn move_with_mouse(window: &Window, press: Option<Press>) -> bool {
        let (Some(press), Some(_)) = (press, current_event(LEFT_MOUSE_DRAGGED)) else { return false };
        let Some(native) = crate::drag_image::native_window(window) else { return false };
        // SAFETY: the event is the press on this window, on the AppKit main thread.
        unsafe {
            let _: () = msg_send![&*native, performWindowDragWithEvent: &*press];
        }
        true
    }

    pub(super) fn resize_with_mouse(_: &Window, _: ResizeEdge, _: &App) -> bool {
        false
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use super::*;
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    pub(super) type Press = ();

    pub(super) fn press() -> Option<Press> {
        None
    }

    /// The position in the window is current here.
    pub(super) fn mouse_location() -> Option<Point<f32>> {
        None
    }

    pub(super) fn bounds(window: &Window) -> Option<Bounds<f32>> {
        let hwnd = crate::drag_image::native_window(window)?;
        let mut rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: the HWND is borrowed from the live window and rect is writable.
        let ok = unsafe { GetWindowRect(hwnd as _, &mut rect) };
        let scale = window.scale_factor();
        let scaled = |value: i32| value as f32 / scale;
        (ok != 0).then(|| {
            Bounds::new(point(scaled(rect.left), scaled(rect.top)), size(scaled(rect.right - rect.left), scaled(rect.bottom - rect.top)))
        })
    }

    pub(super) fn set_bounds(window: &mut Window, bounds: Bounds<f32>, cx: &App) {
        let Some(hwnd) = crate::drag_image::native_window(window) else { return };
        let scale = window.scale_factor();
        let scaled = move |value: f32| (value * scale).round() as i32;
        // The window's procedure calls back into GPUI, which must have let go of the window.
        cx.foreground_executor()
            .spawn(async move {
                // SAFETY: the HWND is checked, as the window may have closed since.
                unsafe {
                    if IsWindow(hwnd as _) != 0 {
                        SetWindowPos(
                            hwnd as _,
                            std::ptr::null_mut(),
                            scaled(bounds.origin.x),
                            scaled(bounds.origin.y),
                            scaled(bounds.size.width),
                            scaled(bounds.size.height),
                            SWP_NOACTIVATE | SWP_NOZORDER,
                        );
                    }
                }
            })
            .detach();
    }

    pub(super) fn move_with_mouse(_: &Window, _: Option<Press>) -> bool {
        false
    }

    pub(super) fn resize_with_mouse(_: &Window, _: ResizeEdge, _: &App) -> bool {
        false
    }
}

/// On Linux the window manager does both, no smaller than the window's minimum size. It doesn't resize popups, which are given their
/// bounds as on the other systems.
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod platform {
    use super::*;

    pub(super) type Press = ();

    pub(super) fn press() -> Option<Press> {
        None
    }

    /// The position in the window is current here.
    pub(super) fn mouse_location() -> Option<Point<f32>> {
        None
    }

    pub(super) fn bounds(window: &Window) -> Option<Bounds<f32>> {
        Some(window.bounds().map(f32::from))
    }

    /// Wayland leaves the place of a window to the system.
    pub(super) fn set_bounds(window: &mut Window, bounds: Bounds<f32>, _: &App) {
        if !crate::drag_image::place_x11_window(window, bounds.map(px)) {
            window.resize(bounds.size.map(px));
        }
    }

    pub(super) fn move_with_mouse(window: &Window, _: Option<Press>) -> bool {
        window.start_window_move();
        true
    }

    pub(super) fn resize_with_mouse(window: &Window, edge: ResizeEdge, _: &App) -> bool {
        if crate::popup_window::is_linux_popup(window) {
            return false;
        }
        window.start_window_resize(edge);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edges_and_their_corners() {
        let window = size(600., 400.);
        let at = |x, y| edge_at(point(x, y), window, ZONE, Tiling::default());
        assert_eq!(at(300., 200.), None);
        assert_eq!(at(300., ZONE - 1.), Some(ResizeEdge::Top));
        assert_eq!(at(2. * ZONE - 1., 1.), Some(ResizeEdge::TopLeft));
        assert_eq!(at(1., 2. * ZONE - 1.), Some(ResizeEdge::TopLeft));
        assert_eq!(at(1., 2. * ZONE), Some(ResizeEdge::Left));
        assert_eq!(at(599., 399.), Some(ResizeEdge::BottomRight));
        assert_eq!(at(599., 200.), Some(ResizeEdge::Right));
        assert_eq!(at(-1., 200.), None);
        // The cursor's areas are the same.
        for x in (0..600).map(|x| x as f32 + 0.5) {
            for y in [0.5, ZONE + 0.5, 2. * ZONE + 0.5, 200., 400. - 2. * ZONE + 0.5, 400. - ZONE + 0.5] {
                let zone = zones(window, ZONE, Tiling::default()).into_iter().find(|(zone, _)| zone.contains(&point(x, y)));
                assert_eq!(zone.map(|(_, edge)| edge), at(x, y), "{x},{y}");
            }
        }
    }

    #[test]
    fn a_maximized_side_stays() {
        let window = size(600., 400.);
        let sides = Tiling { left: true, right: true, ..Default::default() };
        let at = |x, y, fixed| edge_at(point(x, y), window, WAYLAND_ZONE, fixed);
        assert_eq!(at(1., 200., sides), None);
        assert_eq!(at(1., 1., sides), Some(ResizeEdge::Top));
        assert_eq!(at(7., 200., Tiling::default()), Some(ResizeEdge::Left));
        assert_eq!(zones(window, WAYLAND_ZONE, Tiling::tiled()), []);
        assert_eq!(zones(window, WAYLAND_ZONE, Tiling::default()).len(), 12);
    }

    #[test]
    fn drags_change_the_bounds() {
        let start = Bounds::new(point(100., 100.), size(600., 400.));
        let minimum = size(500., 300.);
        let drag = |edge, x, y| updated_bounds(start, edge, point(x, y), minimum);
        assert_eq!(drag(None, 10., -20.), Bounds::new(point(110., 80.), start.size));
        assert_eq!(drag(Some(ResizeEdge::BottomRight), 10., 20.), Bounds::new(start.origin, size(610., 420.)));
        assert_eq!(drag(Some(ResizeEdge::TopLeft), 10., 20.), Bounds::new(point(110., 120.), size(590., 380.)));
        // No smaller than the minimum, the opposite edge staying where it is.
        assert_eq!(drag(Some(ResizeEdge::TopLeft), 300., 300.), Bounds::new(point(200., 200.), minimum));
        assert_eq!(drag(Some(ResizeEdge::Right), -300., 50.), Bounds::new(start.origin, size(500., 400.)));
    }
}
