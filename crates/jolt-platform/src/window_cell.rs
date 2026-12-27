//! gpui's window on Linux: its corners and shadow, and where popups go.

use std::cell::{Cell, Ref, RefCell, RefMut};
use std::rc::{Rc, Weak};

use crate::bordered_scene::bordered;
use gpui::popup::{PopupAnchor, PopupConstraintAdjustment, PopupGravity};
use gpui::{
    AnyWindowHandle, Bounds, ClientShadow, Corners, DispatchEventResult, DrawOutcome, Hsla, Pixels, Platform, PlatformInput,
    PlatformWindow, Point, RequestFrameOptions, Scene, Size, WindowBounds, WindowKind, WindowParams, point, px, size,
};

thread_local! {
    static WINDOWS: RefCell<Vec<Weak<WindowCell>>> = const { RefCell::new(Vec::new()) };
}

/// How the corners of a window look, in the system's units. gpui rounds them, as Wayland and X11 leave windows square.
#[derive(Clone, Copy, Debug, PartialEq)]
struct RoundedCorners {
    radius: Pixels,
    /// The line along a popup's edge. A frame draws its own.
    border: Option<Hsla>,
}

/// The shadow around a frame or dialog on Wayland. The Java runtime draws it for IntelliJ, with nothing about it in IntelliJ's own code.
/// Its license isn't one to port from, so these values were worked out from how the shadow looks: over a white ground every pixel around
/// a frame and a popup is within two levels of 255.
fn frame_shadow(is_active: bool, corners: Option<RoundedCorners>) -> ClientShadow {
    let corner_radius = corners.map_or(px(10.5), |corners| corners.radius);
    ClientShadow { reach: px(10.), corner_radius, opacity: if is_active { 0.627 } else { 0.25 } }
}

/// The shadow of a popup.
const POPUP_SHADOW: ClientShadow = ClientShadow { reach: px(5.), corner_radius: px(5.5), opacity: 0.25 };

fn find(handle: AnyWindowHandle) -> Option<Rc<WindowCell>> {
    WINDOWS.with_borrow(|windows| windows.iter().filter_map(Weak::upgrade).find(|window| window.handle == handle))
}

/// Whether a window is a popup, and the bounds of the frame or dialog that it belongs to in the end or is itself
/// (`WaylandUtil.getValidBoundsForPopup`), in the system's units.
pub fn frame_of(window: AnyWindowHandle) -> Option<(bool, Bounds<Pixels>)> {
    let window = find(window)?;
    Some((window.owner.is_some(), window.frame().content_bounds()))
}

/// `WindowRoundedCornersManager.setRoundedCorners`, by a radius in the system's units.
pub fn round_corners(window: AnyWindowHandle, radius: Pixels, border: Option<Hsla>) {
    if let Some(window) = find(window) {
        window.corners.set(Some(RoundedCorners { radius, border }));
    }
}

/// Places a new popup, which knows only where it is to be on the screen, in the window that it belongs to.
pub fn anchor(params: &mut WindowParams, is_wayland: bool) {
    let WindowKind::AnchoredPopup(popup) = &mut params.kind else { return };
    let Some(owner) = find(popup.parent) else { return };
    let mut bounds = params.window_bounds.get_bounds();
    if is_wayland {
        // `AbstractPopup.fitIntoParentBounds`: "The Wayland server may refuse to show a popup whose top-left corner is located
        // outside the parent toplevel's bounds."
        bounds.origin = nearest(bounds.origin, owner.frame().content_bounds());
        params.window_bounds = WindowBounds::Windowed(bounds);
        // Only the system knows where the screen ends.
        popup.constraint_adjustment = PopupConstraintAdjustment::SLIDE_X | PopupConstraintAdjustment::SLIDE_Y;
    }
    let origin = owner.window().bounds().origin;
    let (anchor, offset) = anchored(bounds.origin, owner.content_bounds());
    let anchor = anchor - origin;
    popup.anchor_rect = Bounds::new(anchor, size(px(1.), px(1.)));
    popup.offset = offset;
    popup.anchor = PopupAnchor::TopLeft;
    popup.gravity = PopupGravity::BottomRight;
    popup.grab = false;
}

/// The place in `area` that is nearest to `at`.
fn nearest(at: Point<Pixels>, area: Bounds<Pixels>) -> Point<Pixels> {
    at.min(&(area.bottom_right() - point(px(1.), px(1.)))).max(&area.origin)
}

/// The anchor for a popup at `at`, which has to be in its owner's `area`, and how far from there the popup is.
fn anchored(at: Point<Pixels>, area: Bounds<Pixels>) -> (Point<Pixels>, Point<Pixels>) {
    let anchor = nearest(at, area);
    (anchor, at - anchor)
}

pub struct WindowCell {
    handle: AnyWindowHandle,
    window: RefCell<Box<dyn PlatformWindow>>,
    /// `Window.getOwner` of a popup, which may be a popup too.
    owner: Option<Weak<WindowCell>>,
    corners: Cell<Option<RoundedCorners>>,
    /// Where in the window the mouse holds it, while it moves a popup.
    held_at: Cell<Option<Point<Pixels>>>,
    /// The size asked for before the first frame, which gpui drops for a popup on Wayland; none once that was drawn.
    early_size: Cell<Option<Option<Size<Pixels>>>>,
    platform: Rc<dyn Platform>,
}

impl WindowCell {
    /// `owner` is the one of a popup.
    pub fn new(
        window: Box<dyn PlatformWindow>,
        handle: AnyWindowHandle,
        owner: Option<AnyWindowHandle>,
        platform: Rc<dyn Platform>,
    ) -> Rc<Self> {
        let this = Rc::new(Self {
            handle,
            window: RefCell::new(window),
            owner: owner.map(|owner| find(owner).as_ref().map(Rc::downgrade).unwrap_or_default()),
            corners: Cell::new(None),
            held_at: Cell::new(None),
            early_size: Cell::new(Some(None)),
            platform,
        });
        WINDOWS.with_borrow_mut(|windows| {
            windows.retain(|window| window.strong_count() > 0);
            windows.push(Rc::downgrade(&this));
        });
        this
    }

    /// The corners asked for, or else those of a frame or dialog, whose content draws the line along them.
    fn shown_corners(&self) -> Option<RoundedCorners> {
        self.corners.get().or_else(|| {
            let window = self.window();
            let radius =
                jolt_ui::window_header::corner_radius(window.window_decorations(), window.is_maximized() || window.is_fullscreen());
            (self.owner.is_none() && radius > px(0.)).then_some(RoundedCorners { radius, border: None })
        })
    }

    /// Whether the frame or one of its popups has the keyboard.
    fn has_keyboard(self: &Rc<Self>) -> bool {
        let active = self.platform.active_window().and_then(find);
        active.is_some_and(|window| Rc::ptr_eq(&window.frame(), self))
    }

    pub fn draw(self: &Rc<Self>, scene: &Scene) -> DrawOutcome {
        let window = self.window();
        let corners = self.shown_corners();
        window.set_client_shadow(Some(match self.owner {
            Some(_) => POPUP_SHADOW,
            None => frame_shadow(self.has_keyboard(), corners),
        }));
        window.set_corner_clip(Corners::all(corners.map_or(px(0.), |corners| corners.radius)));
        match corners {
            Some(RoundedCorners { radius, border: Some(color) }) => {
                window.draw(&bordered(scene, window.content_size(), window.scale_factor(), radius, color))
            }
            _ => window.draw(scene),
        }
    }

    pub fn resize(&self, size: Size<Pixels>) {
        if self.owner.is_some() && self.early_size.get().is_some() {
            self.early_size.set(Some(Some(size)));
        }
        self.window_mut().resize(size);
    }

    /// Has the window follow the mouse until the button is let go. Window managers on X11 don't do that for popups, and on Wayland
    /// nothing does.
    pub fn start_window_move(&self) {
        let window = self.window();
        match self.owner {
            Some(_) => self.held_at.set(Some(window.mouse_position())),
            None => window.start_window_move(),
        }
    }

    /// Whether the input was the mouse moving the window.
    fn is_moved(&self, input: &PlatformInput) -> bool {
        let Some(held_at) = self.held_at.get() else { return false };
        match input {
            PlatformInput::MouseMove(event) if event.pressed_button.is_some() => {
                let window = self.window();
                let origin = window.bounds().origin + event.position - held_at;
                let scale = window.scale_factor();
                jolt_ui::drag_image::move_x11_window(&**window, origin.map(|value| f32::from(value) * scale))
            }
            PlatformInput::MouseMove(_) | PlatformInput::MouseUp(_) => {
                self.held_at.set(None);
                false
            }
            _ => false,
        }
    }

    pub fn on_request_frame(self: &Rc<Self>, mut callback: Box<dyn FnMut(RequestFrameOptions)>) {
        let this = Rc::downgrade(self);
        self.window().on_request_frame(Box::new(move |options| {
            if let Some((this, size)) = this.upgrade().and_then(|this| this.early_size.take().flatten().map(|size| (this, size))) {
                this.window_mut().resize(size);
            }
            callback(options);
        }));
    }

    pub fn window(&self) -> Ref<'_, Box<dyn PlatformWindow>> {
        self.window.borrow()
    }

    pub fn window_mut(&self) -> RefMut<'_, Box<dyn PlatformWindow>> {
        self.window.borrow_mut()
    }

    fn frame(self: &Rc<Self>) -> Rc<Self> {
        self.owner.as_ref().and_then(Weak::upgrade).map_or_else(|| self.clone(), |owner| owner.frame())
    }

    /// Brings the frame of a popup to the front, unless it is there: gpui only hands the popup the keyboard.
    pub fn activate_frame(self: &Rc<Self>) {
        let frame = self.frame();
        if self.owner.is_some() && !frame.has_keyboard() {
            frame.window().activate();
        }
    }

    /// Where it is on the screen, without the shadow that it may draw itself.
    fn content_bounds(&self) -> Bounds<Pixels> {
        let window = self.window();
        match window.inner_window_bounds() {
            WindowBounds::Windowed(bounds) => bounds,
            // Those are the ones that it will go back to.
            _ => window.bounds(),
        }
    }

    pub fn on_input(self: &Rc<Self>, mut callback: Box<dyn FnMut(PlatformInput) -> DispatchEventResult>) {
        let this = Rc::downgrade(self);
        self.window().on_input(Box::new(move |input| match this.upgrade() {
            Some(this) if this.is_moved(&input) => DispatchEventResult::default(),
            _ => callback(input),
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_popup_is_anchored_in_its_window() {
        let at = |x, y| point(px(x), px(y));
        let area = Bounds::new(at(10., 10.), size(px(200.), px(100.)));
        assert_eq!(nearest(at(300., 0.), area), at(209., 10.));
        assert_eq!(anchored(at(50., 60.), area), (at(50., 60.), at(0., 0.)));
        // Beside it, as a submenu.
        assert_eq!(anchored(at(215., 60.), area), (at(209., 60.), at(6., 0.)));
        assert_eq!(anchored(at(5., 120.), area), (at(10., 109.), at(-5., 11.)));
    }
}
