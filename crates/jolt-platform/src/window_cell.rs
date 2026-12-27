//! gpui's window on Linux, and the keyboard of popups.
//!
//! The system never gives a popup the keyboard, which stays with the frame or dialog that it belongs to: on X11 window managers
//! leave popups alone, and on Wayland only one that grabs all input has it. AWT has it like that on every system: a popup's window
//! isn't the active one, and what is typed goes to the component with the focus in it all the same. So each frame knows which of
//! its popups has the focus, and hands it the keys and the text typed.

use std::cell::{Cell, Ref, RefCell, RefMut};
use std::rc::{Rc, Weak};

use crate::bordered_scene::bordered;
use gpui::popup::{PopupAnchor, PopupConstraintAdjustment, PopupGravity};
use gpui::{
    AnyWindowHandle, Bounds, ClientShadow, Corners, DispatchEventResult, DrawOutcome, ForegroundExecutor, Hsla, Pixels, PlatformInput,
    PlatformInputHandler, PlatformWindow, Point, RequestFrameOptions, Scene, Size, WindowBounds, WindowKind, WindowParams, point, px, size,
};

type OnInput = Box<dyn FnMut(PlatformInput) -> DispatchEventResult>;
type OnActive = Box<dyn FnMut(bool)>;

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
    WINDOWS.with_borrow(|windows| windows.iter().filter_map(Weak::upgrade).find(|window| window.handle == handle && !window.closed.get()))
}

/// The window with the focus, where `active` is the one that the system says has it.
pub fn focused(active: AnyWindowHandle) -> AnyWindowHandle {
    find(active).map_or(active, |frame| frame.focused_window().handle)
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
pub fn anchor(params: &mut WindowParams) {
    let WindowKind::AnchoredPopup(popup) = &mut params.kind else { return };
    let Some(owner) = find(popup.parent) else { return };
    // `AbstractPopup.fitIntoParentBounds`: "The Wayland server may refuse to show a popup whose top-left corner is located
    // outside the parent toplevel's bounds."
    let mut bounds = params.window_bounds.get_bounds();
    bounds.origin = nearest(bounds.origin, owner.frame().content_bounds());
    params.window_bounds = WindowBounds::Windowed(bounds);
    let origin = owner.window().bounds().origin;
    let (anchor, offset) = anchored(bounds.origin, owner.content_bounds());
    let anchor = anchor - origin;
    popup.anchor_rect = Bounds::new(anchor, size(px(1.), px(1.)));
    popup.offset = offset;
    popup.anchor = PopupAnchor::TopLeft;
    popup.gravity = PopupGravity::BottomRight;
    // Only the system knows where the screen ends.
    popup.constraint_adjustment = PopupConstraintAdjustment::SLIDE_X | PopupConstraintAdjustment::SLIDE_Y;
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
    /// `Window.getOwner` of a popup, which may be a popup too. Its window stays until this one is gone: to close it before is an
    /// error on Wayland, which ends the app.
    owner: Option<Rc<WindowCell>>,
    /// `Window.isFocusableWindow`: whether a click on it moves the focus there.
    focusable: Cell<bool>,
    closed: Cell<bool>,
    corners: Cell<Option<RoundedCorners>>,
    /// Where in the window the mouse holds it, while it moves a popup.
    held_at: Cell<Option<Point<Pixels>>>,
    /// The size asked for before the first frame, which gpui drops for a popup on Wayland; none once that was drawn.
    early_size: Cell<Option<Option<Size<Pixels>>>>,
    /// Whether the system says that it has the keyboard, for a frame.
    has_keyboard: Cell<bool>,
    /// The popup of this frame that has the focus.
    popup: RefCell<Weak<WindowCell>>,
    /// What the window has been told last.
    is_active: Cell<bool>,
    on_input: RefCell<Option<OnInput>>,
    on_active: RefCell<Option<OnActive>>,
    on_close: RefCell<Option<Box<dyn FnOnce()>>>,
    /// Where text goes, while another of the frame's windows has the focus.
    text: RefCell<Option<PlatformInputHandler>>,
    executor: ForegroundExecutor,
}

impl WindowCell {
    /// `owner` is the one of a popup. A `focusable` popup has the focus as it opens.
    pub fn new(
        window: Box<dyn PlatformWindow>,
        handle: AnyWindowHandle,
        owner: Option<AnyWindowHandle>,
        focusable: bool,
        executor: ForegroundExecutor,
    ) -> Rc<Self> {
        let is_active = window.is_active();
        let owner = owner.and_then(find);
        let this = Rc::new(Self {
            handle,
            window: RefCell::new(window),
            focusable: Cell::new(focusable || owner.is_none()),
            owner,
            closed: Cell::new(false),
            corners: Cell::new(None),
            held_at: Cell::new(None),
            early_size: Cell::new(Some(None)),
            has_keyboard: Cell::new(is_active),
            popup: RefCell::default(),
            is_active: Cell::new(is_active),
            on_input: RefCell::default(),
            on_active: RefCell::default(),
            on_close: RefCell::default(),
            text: RefCell::default(),
            executor,
        });
        WINDOWS.with_borrow_mut(|windows| {
            windows.retain(|window| window.strong_count() > 0);
            windows.push(Rc::downgrade(&this));
        });
        if this.owner.is_some() && focusable {
            this.focus();
        }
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

    pub fn draw(&self, scene: &Scene) -> DrawOutcome {
        let window = self.window();
        let corners = self.shown_corners();
        window.set_client_shadow(Some(match self.owner {
            Some(_) => POPUP_SHADOW,
            None => frame_shadow(self.has_keyboard.get(), corners),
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
        self.owner.as_ref().map_or_else(|| self.clone(), Self::frame)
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

    /// The one of this frame's windows that has the focus.
    fn focused_window(self: &Rc<Self>) -> Rc<Self> {
        self.popup.borrow().upgrade().filter(|popup| !popup.closed.get()).unwrap_or_else(|| self.clone())
    }

    fn has_focus(self: &Rc<Self>) -> bool {
        Rc::ptr_eq(&self.frame().focused_window(), self)
    }

    /// Whether it is the active window, as far as it has been told.
    pub fn is_active(&self) -> bool {
        self.is_active.get()
    }

    /// Moves the focus here from another of the frame's windows, which both hear of once the app is done with what it does.
    fn focus(self: &Rc<Self>) {
        if let Some(before) = self.take_focus() {
            let this = self.clone();
            self.executor
                .spawn(async move {
                    before.tell();
                    this.tell();
                })
                .detach();
        }
    }

    /// The window that had the focus until now.
    fn take_focus(self: &Rc<Self>) -> Option<Rc<Self>> {
        let frame = self.frame();
        let before = frame.focused_window();
        if Rc::ptr_eq(&before, self) {
            return None;
        }
        // The system sends text to the frame.
        let text = frame.window_mut().take_input_handler();
        *before.text.borrow_mut() = text;
        *frame.popup.borrow_mut() = if Rc::ptr_eq(&frame, self) { Weak::new() } else { Rc::downgrade(self) };
        if let Some(text) = self.text.take() {
            frame.window_mut().set_input_handler(text);
        }
        Some(before)
    }

    /// Tells the window whether it is active, if that has changed.
    fn tell(self: &Rc<Self>) {
        if self.closed.get() {
            return;
        }
        let is_active = self.has_focus() && self.frame().has_keyboard.get();
        if self.is_active.replace(is_active) != is_active {
            // It may come here again.
            let callback = self.on_active.take();
            if let Some(mut callback) = callback {
                callback(is_active);
                self.on_active.borrow_mut().get_or_insert(callback);
            }
        }
    }

    pub fn activate(self: &Rc<Self>) {
        self.focusable.set(true);
        self.focus();
        let frame = self.frame();
        if self.owner.is_none() || !frame.has_keyboard.get() {
            frame.window().activate();
        }
    }

    pub fn on_active_status_change(self: &Rc<Self>, callback: OnActive) {
        *self.on_active.borrow_mut() = Some(callback);
        let this = Rc::downgrade(self);
        self.window().on_active_status_change(Box::new(move |active| {
            if let Some(this) = this.upgrade() {
                this.has_keyboard.set(active);
                this.focused_window().tell();
                this.tell();
            }
        }));
    }

    pub fn on_input(self: &Rc<Self>, callback: OnInput) {
        *self.on_input.borrow_mut() = Some(callback);
        let this = Rc::downgrade(self);
        self.window().on_input(Box::new(move |input| match this.upgrade() {
            Some(this) => this.input(input),
            None => DispatchEventResult::default(),
        }));
    }

    fn input(self: &Rc<Self>, input: PlatformInput) -> DispatchEventResult {
        if self.is_moved(&input) {
            return DispatchEventResult::default();
        }
        let window = match &input {
            PlatformInput::KeyDown(_) | PlatformInput::KeyUp(_) | PlatformInput::ModifiersChanged(_) => self.focused_window(),
            PlatformInput::MouseDown(_) if self.focusable.get() => {
                if let Some(before) = self.take_focus() {
                    before.tell();
                    self.tell();
                }
                self.clone()
            }
            _ => self.clone(),
        };
        let callback = window.on_input.take();
        let Some(mut callback) = callback else { return DispatchEventResult::default() };
        let result = callback(input);
        window.on_input.borrow_mut().get_or_insert(callback);
        result
    }

    pub fn set_input_handler(self: &Rc<Self>, handler: PlatformInputHandler) {
        if self.has_focus() {
            self.frame().window_mut().set_input_handler(handler);
        } else {
            *self.text.borrow_mut() = Some(handler);
        }
    }

    pub fn take_input_handler(self: &Rc<Self>) -> Option<PlatformInputHandler> {
        if self.has_focus() { self.frame().window_mut().take_input_handler() } else { self.text.take() }
    }

    /// Where the text cursor is, for what an input method shows.
    pub fn update_ime_position(self: &Rc<Self>, mut bounds: Bounds<Pixels>) {
        if self.has_focus() {
            let frame = self.frame();
            bounds.origin += self.window().bounds().origin - frame.window().bounds().origin;
            frame.window().update_ime_position(bounds);
        }
    }

    pub fn on_close(self: &Rc<Self>, callback: Box<dyn FnOnce()>) {
        *self.on_close.borrow_mut() = Some(callback);
        let this = Rc::downgrade(self);
        self.window().on_close(Box::new(move || {
            if let Some(callback) = this.upgrade().and_then(|this| this.on_close.take()) {
                callback();
            }
        }));
    }

    /// The app is done with the window: its popups close too (`Window.dispose`), and the focus goes back to its owner.
    pub fn close(self: &Rc<Self>) {
        let had_focus = self.has_focus();
        let mut owner = self.owner.as_ref();
        while let Some(next) = owner.filter(|owner| owner.closed.get() || !owner.focusable.get()) {
            owner = next.owner.as_ref();
        }
        if let Some(owner) = owner.filter(|_| had_focus) {
            owner.focus();
        }
        self.closed.set(true);
        self.on_close.take();
        let is_own = |window: &Rc<Self>| window.owner.as_ref().is_some_and(|owner| Rc::ptr_eq(owner, self));
        let popups = WINDOWS.with_borrow(|windows| windows.iter().filter_map(Weak::upgrade).filter(is_own).collect::<Vec<_>>());
        for close in popups.iter().filter_map(|popup| popup.on_close.take()) {
            self.executor.spawn(async move { close() }).detach();
        }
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
