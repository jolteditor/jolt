// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ui/WindowRoundedCornersManager.java
// - platform/platform-impl/src/com/intellij/ui/popup/AbstractPopup.java (show)
// - platform/util/ui/src/com/intellij/ui/PopupBorder.java
// - platform/lang-impl/src/com/intellij/ui/popup/PopupPositionManager.java (PositionAdjuster)

//! A heavyweight popup's window (`AbstractPopup.show` on a `HeavyWeightWindow`): borderless,
//! with the system's shadow, its corners rounded by the runtime
//! (`WindowRoundedCornersManager.setRoundedCorners`) and, in a dark theme on macOS, its border
//! drawn by the runtime on the window too (`[cornerType, borderColor]`), the content's border
//! left empty. Otherwise the content draws the border (`PopupBorder`): a rectangle a pixel wide
//! inside its bounds, which the rounded window clips at the corners.

use std::cell::RefCell;
use std::time::Duration;

use futures::channel::oneshot;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, Bounds, Context, Div, FocusHandle, Hsla, IntoElement, ParentElement, Pixels, Point, Size, Styled, Window, WindowId, div, point, px,
};

use crate::ActiveTheme;

/// `PopupCornerType`: how the window's corners are rounded.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PopupCornerType {
    /// `IdeaPopupMenuUI.CORNER_RADIUS` (`PopupMenu.borderCornerRadius`).
    RoundedWindow,
    /// `ToolTip.borderCornerRadius`.
    RoundedTooltip,
    /// `ToolTip.multilineBorderCornerRadius`.
    RoundedMultilineTooltip,
    None,
}

/// `WindowRoundedCornersManager.cornerRadius`.
pub fn corner_radius(corner: PopupCornerType, cx: &App) -> f32 {
    match corner {
        PopupCornerType::RoundedWindow => cx.theme().int("PopupMenu.borderCornerRadius", 8) as f32,
        PopupCornerType::RoundedTooltip => tooltip_radius(cx),
        PopupCornerType::RoundedMultilineTooltip => cx.theme().int("ToolTip.multilineBorderCornerRadius", tooltip_radius(cx) as i32) as f32,
        PopupCornerType::None => 0.,
    }
}

fn tooltip_radius(cx: &App) -> f32 {
    cx.theme().int("ToolTip.borderCornerRadius", 4) as f32
}

/// Whether the window draws a popup's border itself (`AbstractPopup.show`: on macOS in a dark
/// theme, `UIUtil.isUnderDarcula`), rather than the content (`PopupBorder`).
pub fn window_draws_border(cx: &App) -> bool {
    cfg!(target_os = "macos") && cx.theme().is_dark()
}

/// The border the content draws inside its bounds: the popup's, unless the window draws it.
pub fn content_border(border: Option<Hsla>, cx: &App) -> Option<Hsla> {
    border.filter(|_| !window_draws_border(cx))
}

/// Whether a popup's default border takes room in its content (`PopupBorder.Factory.create`): not
/// on macOS, where the window's shadow has a rim, unless the theme asks for one.
fn paints_default_border(cx: &App) -> bool {
    !cfg!(target_os = "macos") || cx.theme().bool("Popup.paintBorder", false)
}

/// `PopupBorder.Factory.create(true, true)`: the border a window's root draws itself, a pixel wide.
pub fn root_border(cx: &App) -> Option<Hsla> {
    paints_default_border(cx).then(|| default_border(cx))
}

/// [`content_border`] for a popup showing the default border.
pub fn default_content_border(cx: &App) -> Option<Hsla> {
    content_border(paints_default_border(cx).then(|| default_border(cx)), cx)
}

/// The room a border the content draws takes on each side (`PopupBorder.getBorderInsets`).
pub fn border_inset(border: Option<Hsla>) -> f32 {
    if border.is_some() { 1. } else { 0. }
}

/// Where a popup asked for at `origin` goes: `AbstractPopup.show` moves it up and left by the
/// border the content draws, for the content in it to start there.
pub fn shown_at(origin: Point<Pixels>, border: Option<Hsla>) -> Point<Pixels> {
    let inset = px(border_inset(border));
    origin - point(inset, inset)
}

/// A popup's content inside the border it draws, if it does (`MyContentPanel`).
pub fn bordered(border: Option<Hsla>, content: impl IntoElement) -> Div {
    div()
        .size_full()
        .when_some(border, |frame, color| frame.border_1().border_color(color))
        .child(div().relative().size_full().child(content))
}

/// The room, both sides together, of a default border that the window takes over once it shows: the
/// content's preferred size still has it when the popup is placed.
fn taken_over_border(cx: &App) -> f32 {
    if paints_default_border(cx) && window_draws_border(cx) { 2. } else { 0. }
}

/// Where a popup `size` large asked for at `origin` goes to be all on the screen
/// (`AbstractPopup.adjustAndFitToScreen`).
pub fn fitted(origin: Point<Pixels>, size: Size<f32>, parent: &Window, cx: &App) -> Point<Pixels> {
    let Some(display) = parent.display(cx) else { return origin };
    let mut bounds = Bounds::new(origin, size.map(|side| px(side + taken_over_border(cx))));
    crate::help_tooltip::move_to_fit(&mut bounds, display.visible_bounds());
    bounds.origin
}

/// `PositionAdjuster.DEFAULT_GAP`.
const BESIDE_GAP: Pixels = px(5.);

/// Where a popup `size` large goes beside another (`PositionAdjuster.adjustBounds` for `RIGHT`, then
/// `LEFT`): to its right, else to its left, else cut to the wider side.
pub fn beside(other: Bounds<Pixels>, size: Size<Pixels>, screen: Bounds<Pixels>) -> Bounds<Pixels> {
    let crop = |bounds: Bounds<Pixels>, to: Bounds<Pixels>| {
        let cut = bounds.intersect(&to);
        Bounds::new(cut.origin, cut.size.map(|side| side.max(px(0.))))
    };
    let right = Bounds::new(point(other.right() + BESIDE_GAP, other.top()), size);
    let left = Bounds::new(point(other.left() - BESIDE_GAP - size.width, other.top()), size);
    for bounds in [right, left] {
        if screen.contains(&bounds.origin) && bounds.right() <= screen.right() && bounds.bottom() <= screen.bottom() {
            return bounds;
        }
    }
    let to_the_right = crop(Bounds::new(right.origin, screen.size), screen);
    let to_the_left = crop(
        Bounds::new(point(screen.left(), other.top()), gpui::size(other.left() - screen.left() - BESIDE_GAP, screen.size.height)),
        screen,
    );
    let area = |bounds: &Bounds<Pixels>| (f32::from(bounds.size.width), f32::from(bounds.size.height));
    if area(&to_the_left) >= area(&to_the_right) {
        crop(Bounds::new(point(to_the_left.right() - size.width, to_the_left.top()), size), to_the_left)
    } else {
        crop(Bounds::new(to_the_right.origin, size), to_the_right)
    }
}

/// Tells `on_mouse_move` where on the screen the mouse moves over the window that this is in.
pub(crate) fn mouse_listener(on_mouse_move: std::rc::Rc<dyn Fn(gpui::Point<Pixels>, &mut App)>) -> impl IntoElement {
    let listen = move |_: Bounds<Pixels>, (), window: &mut Window, _: &mut App| {
        window.on_mouse_event(move |event: &gpui::MouseMoveEvent, phase, window, cx| {
            if phase == gpui::DispatchPhase::Capture {
                on_mouse_move(window.bounds().origin + event.position, cx);
            }
        });
    };
    gpui::canvas(|_, _, _| (), listen).absolute().size_0()
}

/// The window of a popup the user moves and resizes by its content (`setMovable`, `setResizable`;
/// see [`crate::window_mouse`]).
pub fn resizable_options(bounds: Bounds<Pixels>, display_id: Option<gpui::DisplayId>, minimum: Size<f32>) -> gpui::WindowOptions {
    gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        display_id,
        titlebar: None,
        focus: true,
        kind: gpui::WindowKind::PopUp,
        is_movable: false,
        // The window manager resizes it on Linux (`window_mouse`).
        is_resizable: cfg!(target_os = "linux"),
        window_min_size: Some(minimum.map(px)),
        is_minimizable: false,
        window_background: gpui::WindowBackgroundAppearance::Transparent,
        ..Default::default()
    }
}

/// Where `showInCenterOf` puts a popup `size` large, over `owner`, in whole pixels, rounded toward zero for one larger than
/// that. It centers the content's preferred size before the window takes over the border, whose room still counts.
pub fn centered(owner: Bounds<Pixels>, size: Size<f32>, cx: &App) -> Point<Pixels> {
    let taken_over = taken_over_border(cx);
    let half = |owner: Pixels, size: f32| px(((f32::from(owner) - size - taken_over) / 2.).trunc());
    owner.origin + point(half(owner.size.width, size.width), half(owner.size.height, size.height))
}

/// `JBUI.CurrentTheme.Popup.borderColor(true)`: a popup's border when it shows one with no
/// color of its own.
pub fn default_border(cx: &App) -> Hsla {
    cx.theme().color_or("Popup.borderColor", 0x43454A)
}

/// How far in from its window's left a popup has its items' texts or icons: what a selected item leaves out at the side,
/// and its insets (`JBUI.CurrentTheme.Popup.Selection`).
pub fn content_left(theme: &crate::Theme) -> Pixels {
    theme.px("Popup.Selection.leftRightInset", 8) + theme.insets("Popup.Selection.innerInsets", crate::Insets::new(0, 8, 0, 8)).left
}

/// Where a popup under `component` has its top left (`pointUnderneathOfAlignedHorizontally`): its content starts where the
/// component's does, `inset` in from its left.
pub fn underneath(component: Bounds<Pixels>, inset: f32, cx: &App) -> Point<Pixels> {
    point(component.left() + px(inset) - content_left(cx.theme()), component.bottom())
}

thread_local! {
    /// The owners of the popups that have the focus, one for each popup.
    static OWNERS: RefCell<Vec<WindowId>> = const { RefCell::new(Vec::new()) };
    /// Told once a window owns no popup any more.
    static WAITING: RefCell<Vec<(WindowId, oneshot::Sender<()>)>> = const { RefCell::new(Vec::new()) };
}

/// Held while a popup with the focus shows, for its owner to stay active.
pub struct Owned(WindowId);

impl Owned {
    pub fn by(owner: &Window) -> Self {
        let owner = owner.window_handle().window_id();
        OWNERS.with_borrow_mut(|owners| owners.push(owner));
        Self(owner)
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        OWNERS.with_borrow_mut(|owners| {
            if let Some(index) = owners.iter().position(|owner| *owner == self.0) {
                owners.remove(index);
            }
        });
        if !owns_popup(self.0) {
            let waiting = WAITING.with_borrow_mut(|waiting| waiting.extract_if(.., |(owner, _)| *owner == self.0).collect::<Vec<_>>());
            waiting.into_iter().for_each(|(_, done)| _ = done.send(()));
        }
    }
}

/// Ends once none of `window`'s popups has the focus.
pub fn popups_closed(window: WindowId) -> impl Future<Output = ()> {
    let (done, closed) = oneshot::channel();
    if owns_popup(window) {
        WAITING.with_borrow_mut(|waiting| waiting.push((window, done)));
    }
    async move { _ = closed.await }
}

/// `cancelOnClickOutside`: has `close` called once the popup in `window` has lost the focus to another
/// window, unless it `stays` open for one of its own (a menu, a list).
pub fn close_on_focus_lost<T: 'static>(
    owned: Owned,
    window: &mut Window,
    cx: &mut Context<T>,
    stays: impl Fn(&T, &App) -> bool + Copy + 'static,
    close: impl Fn(&mut T, &mut Context<T>) + Copy + 'static,
) {
    let own = window.window_handle();
    cx.observe_window_activation(window, move |_, window, cx| {
        let _own = &owned;
        cx.notify();
        if window.is_window_active() {
            return;
        }
        // Which window is active is known once that settles.
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(50)).await;
            this.update(cx, |this, cx| {
                if !stays(this, cx) && cx.active_window() != Some(own) {
                    close(this, cx);
                }
            })
            .ok();
        })
        .detach();
    })
    .detach();
}

/// Whether a popup of `window`'s has the focus.
pub fn owns_popup(window: WindowId) -> bool {
    OWNERS.with_borrow(|owners| owners.contains(&window))
}

/// The modifier keys the debug port holds down, which the system knows nothing of.
#[derive(Clone, Copy, Default)]
pub struct HeldByDebugPort(pub gpui::Modifiers);

impl gpui::Global for HeldByDebugPort {}

/// The modifier keys held as `window` shows, also those pressed before it opened.
pub fn held_modifiers(window: &Window, cx: &App) -> gpui::Modifiers {
    match cx.try_global::<HeldByDebugPort>() {
        Some(HeldByDebugPort(held)) if held.modified() => *held,
        _ => window.modifiers(),
    }
}

/// `Window.isActive`: whether a frame or dialog has the focus, or a popup it owns does. A popup's
/// window (a plain `Window`) is never the active one: its nearest owner that is a frame or a
/// dialog stays so, though its components lose the focus.
pub fn is_active(window: &Window, cx: &App) -> bool {
    let handle = window.window_handle();
    // The system's main window, which a popup never becomes on macOS (`configure`); elsewhere the
    // popup is the active window and its owner is known from `Owned`.
    window.is_window_active() || cx.active_window() == Some(handle) || owns_popup(handle.window_id())
}

/// `Component.hasFocus`: focused, in the window that has the focus.
pub fn has_focus(focus: &FocusHandle, window: &Window) -> bool {
    focus.is_focused(window) && window.is_window_active()
}

/// [`has_focus`], for `focus` or anything in it (`UIUtil.isFocusAncestor`).
pub fn contains_focus(focus: &FocusHandle, window: &Window, cx: &App) -> bool {
    focus.contains_focused(window, cx) && window.is_window_active()
}

/// `setNormalWindowLevel(true)`: the popup's window lies among the normal ones, behind another
/// app's that comes to the front, rather than over them all.
pub fn normal_level(window: &Window) {
    #[cfg(target_os = "macos")]
    if let Some(native) = crate::drag_image::native_window(window) {
        native.setLevel(objc2_app_kit::NSNormalWindowLevel);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = window;
}

/// `setFocusable(false)`: makes a newly opened popup window unable to take the focus from its owner.
pub fn make_unfocusable(window: &Window) {
    crate::drag_image::make_unfocusable(window);
}

/// Makes a newly opened window a heavyweight popup's: borderless with the system's shadow,
/// rounded as `corner` says, and given `border` (the popup's border color when it shows one) as
/// the runtime gives it. Only macOS is styled; Windows 11's rounded corners and border color
/// (DWM) aren't ported.
pub fn configure(window: &Window, corner: PopupCornerType, border: Option<Hsla>, cx: &App) {
    configure_mouse(window, corner, border, false, cx)
}

/// [`configure`] for a window that, when `click_through`, leaves the mouse to what is under it.
pub(crate) fn configure_mouse(window: &Window, corner: PopupCornerType, border: Option<Hsla>, click_through: bool, cx: &App) {
    let radius = (corner != PopupCornerType::None).then(|| corner_radius(corner, cx));
    crate::drag_image::make_popup(window, radius, true, click_through, cx);
    if let Some(color) = border.filter(|_| window_draws_border(cx)) {
        crate::drag_image::border_layer(window, 1., color);
    }
}

/// A popup's window that never takes the focus and that can move and change its size while it shows.
pub struct PopupHost(std::rc::Rc<RefCell<HostState>>);

struct HostState {
    window: Option<gpui::AnyWindowHandle>,
    /// Where it should be, and where its window has been put.
    bounds: Bounds<Pixels>,
    shown: Bounds<Pixels>,
    closed: bool,
}

impl PopupHost {
    /// Shows `content` at `bounds` on the screen, which have the room for a border the content draws
    /// ([`default_content_border`]).
    pub fn open<V: gpui::Render + 'static>(content: gpui::Entity<V>, bounds: Bounds<Pixels>, cx: &mut App) -> Self {
        Self::open_with_border(content, bounds, root_border(cx), cx)
    }

    /// One with a border of its own color.
    pub fn open_with_border<V: gpui::Render + 'static>(
        content: gpui::Entity<V>,
        bounds: Bounds<Pixels>,
        border: Option<Hsla>,
        cx: &mut App,
    ) -> Self {
        let state = std::rc::Rc::new(RefCell::new(HostState { window: None, bounds, shown: bounds, closed: false }));
        let options = gpui::WindowOptions {
            window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
            titlebar: None,
            focus: false,
            kind: gpui::WindowKind::PopUp,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            window_background: gpui::WindowBackgroundAppearance::Transparent,
            ..Default::default()
        };
        let task = cx.open_window(options, move |window, cx| {
            configure(window, PopupCornerType::RoundedWindow, border, cx);
            make_unfocusable(window);
            content
        });
        let host = Self(state.clone());
        cx.spawn(async move |cx| {
            let Ok(window) = task.await else { return };
            let closed = {
                let mut state = state.borrow_mut();
                state.window = Some(window.into());
                state.closed
            };
            cx.update(|cx| if closed { Self(state).close(cx) } else { Self(state).follow(cx) });
        })
        .detach();
        host
    }

    /// Where it is on the screen.
    pub fn bounds(&self) -> Bounds<Pixels> {
        self.0.borrow().bounds
    }

    /// Moves it.
    pub fn place(&self, bounds: Bounds<Pixels>, cx: &mut App) {
        self.0.borrow_mut().bounds = bounds;
        self.follow(cx);
    }

    /// The user has moved or resized it.
    pub fn moved(&self, bounds: Bounds<Pixels>) {
        let mut state = self.0.borrow_mut();
        (state.bounds, state.shown) = (bounds, bounds);
    }

    fn follow(&self, cx: &mut App) {
        let (window, from, to) = {
            let mut state = self.0.borrow_mut();
            let (from, to) = (state.shown, state.bounds);
            let Some(window) = state.window.filter(|_| from != to) else { return };
            state.shown = to;
            (window, from, to)
        };
        // The window may be what asks for it.
        cx.defer(move |cx| drop(window.update(cx, |_, window, cx| crate::window_mouse::move_window(window, from, to, cx))));
    }

    pub fn window(&self) -> Option<gpui::AnyWindowHandle> {
        self.0.borrow().window
    }

    pub fn close(&self, cx: &mut App) {
        let window = {
            let mut state = self.0.borrow_mut();
            state.closed = true;
            state.window.take()
        };
        if let Some(window) = window {
            cx.defer(move |cx| drop(window.update(cx, |_, window, _| window.remove_window())));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_popup_goes_beside_another() {
        let rect = |x: f32, y: f32, w: f32, h: f32| Bounds::new(point(px(x), px(y)), gpui::size(px(w), px(h)));
        let screen = rect(0., 30., 1000., 700.);
        let placed = |other, w: f32, h: f32| beside(other, gpui::size(px(w), px(h)), screen);
        assert_eq!(placed(rect(100., 200., 200., 100.), 300., 50.), rect(305., 200., 300., 50.));
        assert_eq!(placed(rect(700., 200., 200., 100.), 300., 50.), rect(395., 200., 300., 50.));
        // Too wide for both: cut at the wider side.
        assert_eq!(placed(rect(500., 200., 200., 100.), 600., 50.), rect(0., 200., 495., 50.));
        assert_eq!(placed(rect(100., 200., 200., 100.), 900., 50.), rect(305., 200., 695., 50.));
        // Too tall: it stays at the other's top.
        assert_eq!(placed(rect(100., 700., 200., 20.), 300., 50.), rect(305., 700., 300., 30.));
    }
}
