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

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use futures::channel::oneshot;
use gpui::popup::PopupOptions;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyWindowHandle, App, Bounds, Context, Div, FocusHandle, Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels,
    Point, Size, Styled, Window, WindowId, WindowKind, div, point, px,
};

use crate::ActiveTheme;
use crate::hover_rest::HoverRest;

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
/// theme, `UIUtil.isUnderDarcula`, on Windows 11 and on Wayland), rather than the content (`PopupBorder`).
pub fn window_draws_border(cx: &App) -> bool {
    #[cfg(target_os = "windows")]
    if crate::drag_image::windows_rounds_corners() {
        return true;
    }
    cfg!(target_os = "macos") && cx.theme().is_dark() || wayland_popups(cx).is_some()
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
    let Some(allowed) = allowed_bounds(parent, cx) else { return origin };
    let mut bounds = Bounds::new(origin, size.map(|side| px(side + taken_over_border(cx))));
    crate::help_tooltip::move_to_fit(&mut bounds, allowed);
    bounds.origin
}

/// `PositionAdjuster.DEFAULT_GAP`.
pub const BESIDE_GAP: Pixels = px(5.);

/// Where a popup may go beside another (`PopupPositionManager.Position`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Right,
    Left,
    Bottom,
}

/// Where a popup `size` large goes beside another (`PositionAdjuster.adjustBounds`): to the first of the `sides` where it is all on
/// the screen, else cut to the widest room there is.
pub fn beside(other: Bounds<Pixels>, sides: &[Side], size: Size<Pixels>, screen: Bounds<Pixels>) -> Bounds<Pixels> {
    let crop = |bounds: Bounds<Pixels>, to: Bounds<Pixels>| {
        let cut = bounds.intersect(&to);
        Bounds::new(cut.origin, cut.size.map(|side| side.max(px(0.))))
    };
    let origin = |side: Side| match side {
        Side::Right => point(other.right() + BESIDE_GAP, other.top()),
        Side::Left => point(other.left() - BESIDE_GAP - size.width, other.top()),
        Side::Bottom => point(other.left(), other.bottom() + BESIDE_GAP),
    };
    for side in sides {
        let bounds = Bounds::new(origin(*side), size);
        if screen.contains(&bounds.origin) && bounds.right() <= screen.right() && bounds.bottom() <= screen.bottom() {
            return bounds;
        }
    }
    let rooms = sides.iter().map(|side| match side {
        Side::Left => {
            let width = other.left() - screen.left() - BESIDE_GAP;
            crop(Bounds::new(point(screen.left(), other.top()), gpui::size(width, screen.size.height)), screen)
        }
        side => crop(Bounds::new(origin(*side), screen.size), screen),
    });
    // The last of the largest, as the boxes are sorted.
    let area = |room: &Bounds<Pixels>| (f32::from(room.size.width), f32::from(room.size.height));
    let Some(room) = rooms.reduce(|most, room| if area(&room) >= area(&most) { room } else { most }) else { return other };
    let x = if room.left() < other.left() { room.right() - size.width } else { room.left() };
    let y = if room.top() < other.top() { room.bottom() - size.height } else { room.top() };
    crop(Bounds::new(point(x, y), size), room)
}

/// A popup's title that moves it (`AbstractPopup.setMovable`'s `WindowMoveListener`). A press with the middle button, or with Shift,
/// closes it (`UIUtil.isCloseClick`).
pub fn moved_by_title<E: gpui::InteractiveElement>(title: E, close: impl Fn(&mut Window, &mut App) + 'static) -> E {
    title.on_any_mouse_down(move |event, window, cx| {
        if crate::press::is_close_press(event) {
            close(window, cx);
        } else if event.button == gpui::MouseButton::Left {
            window.start_window_move();
        }
    })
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
pub fn resizable_options(
    owner: &Window,
    bounds: Bounds<Pixels>,
    display_id: Option<gpui::DisplayId>,
    minimum: Size<f32>,
) -> gpui::WindowOptions {
    gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        display_id,
        titlebar: None,
        focus: true,
        kind: kind(owner),
        is_movable: false,
        // By `window_mouse`.
        is_resizable: false,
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

/// Where a popup `size` large goes to be over `at` (`EditorBasedStatusBarPopup.showPopup`): higher by its content's preferred
/// height, which still has the border then.
pub fn over(at: Point<Pixels>, size: Size<f32>, cx: &App) -> Point<Pixels> {
    at - point(px(0.), px(size.height + taken_over_border(cx)))
}

/// Where a popup `size` large asked for at `origin`, below the caret, goes (`AbstractPopup.guessBestPopupLocation`): over the
/// caret's line, whose top is at `line_top`, if `screen` ends before the popup does. The height of its `title` counts twice there,
/// as `getSizeForPositioning` adds it to a content that has it already.
pub fn best_place(
    origin: Point<Pixels>,
    line_top: Pixels,
    size: Size<f32>,
    title: f32,
    screen: Option<Bounds<Pixels>>,
    cx: &App,
) -> Point<Pixels> {
    let Some(screen) = screen else { return origin };
    let mut bounds = Bounds::new(origin, size.map(|side| px(side + taken_over_border(cx))));
    bounds.size.height += px(title);
    let over_line = line_top - bounds.size.height;
    if bounds.bottom() > screen.bottom() && over_line >= px(0.) {
        bounds.origin.y = over_line;
    }
    crate::help_tooltip::move_to_fit(&mut bounds, screen);
    bounds.origin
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

/// What the platform does for popups on Linux, all in the system's units.
#[derive(Clone, Copy)]
pub struct LinuxPopups {
    /// Whether a window is a popup, and the bounds of the frame or dialog that it belongs to in the end or is itself.
    pub frame_of: fn(AnyWindowHandle) -> Option<(bool, Bounds<Pixels>)>,
    /// Rounds a window's corners by a radius, with a border, where the system doesn't.
    pub round_corners: fn(AnyWindowHandle, Pixels, Option<Hsla>),
}

thread_local! {
    static LINUX_POPUPS: Cell<Option<LinuxPopups>> = const { Cell::new(None) };
}

pub fn set_linux_popups(popups: LinuxPopups) {
    LINUX_POPUPS.set(Some(popups));
}

fn wayland_popups(cx: &App) -> Option<LinuxPopups> {
    LINUX_POPUPS.get().filter(|_| cx.compositor_name() == "Wayland")
}

fn wayland_frame(window: AnyWindowHandle, cx: &App) -> Option<(bool, Bounds<Pixels>)> {
    let (is_popup, bounds) = (wayland_popups(cx)?.frame_of)(window)?;
    Some((is_popup, bounds.map(|value| value / crate::ide_scale::factor())))
}

/// Whether it is a popup that the window manager doesn't handle.
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub(crate) fn is_linux_popup(window: &Window) -> bool {
    LINUX_POPUPS.get().and_then(|popups| (popups.frame_of)(window.window_handle())).is_some_and(|(is_popup, _)| is_popup)
}

/// Whether it is a popup that Wayland places: it can change its size, but isn't moved once it shows.
pub(crate) fn is_placed_by_system(window: &Window, cx: &App) -> bool {
    wayland_frame(window.window_handle(), cx).is_some_and(|(is_popup, _)| is_popup)
}

/// The kind of window that a popup of `owner`'s is. On Linux it belongs to the window that it opens from ("popup's owner must be a
/// toplevel, i.e., a window or another popup that is also a window"), which has the keyboard for it. Wayland shows none without.
pub fn kind(owner: &Window) -> WindowKind {
    kind_in(Some(owner.window_handle()))
}

/// [`kind`] by the owner's handle.
pub fn kind_in(owner: Option<AnyWindowHandle>) -> WindowKind {
    let is_owner = |owner: &AnyWindowHandle| LINUX_POPUPS.get().is_some_and(|popups| (popups.frame_of)(*owner).is_some());
    match owner.filter(is_owner) {
        // The platform places it by its bounds.
        Some(parent) => WindowKind::AnchoredPopup(PopupOptions {
            parent,
            anchor_rect: Bounds::default(),
            anchor: Default::default(),
            gravity: Default::default(),
            constraint_adjustment: Default::default(),
            offset: Point::default(),
            grab: false,
        }),
        None => WindowKind::PopUp,
    }
}

/// Where a popup of `owner`'s may be: on its screen, or in its frame on Wayland, which doesn't tell where the frame is on the
/// screen (`WaylandUtil.getValidBoundsForPopup`).
pub fn allowed_bounds(owner: &Window, cx: &App) -> Option<Bounds<Pixels>> {
    match wayland_frame(owner.window_handle(), cx) {
        Some((_, frame)) => Some(frame),
        None => owner.display(cx).map(|display| display.visible_bounds()),
    }
}

/// [`allowed_bounds`] for a popup of `owner`'s that goes on another `screen`.
pub fn allowed_bounds_on(screen: Option<Bounds<Pixels>>, owner: &Window, cx: &App) -> Option<Bounds<Pixels>> {
    wayland_frame(owner.window_handle(), cx).map(|(_, frame)| frame).or(screen)
}

/// [`allowed_bounds`] for a popup of the window at `place` on the screen, which may be too new to know its own.
pub fn allowed_bounds_at(place: Point<Pixels>, cx: &App) -> Option<Bounds<Pixels>> {
    if let Some((_, frame)) = cx.active_window().and_then(|window| wayland_frame(window, cx)) {
        return Some(frame);
    }
    cx.displays().iter().find(|display| display.bounds().contains(&place)).map(|display| display.visible_bounds())
}

thread_local! {
    /// The owners of the popups that have the focus, one for each popup.
    static OWNERS: RefCell<Vec<WindowId>> = const { RefCell::new(Vec::new()) };
    /// Told once a window owns no popup any more.
    static WAITING: RefCell<Vec<(WindowId, oneshot::Sender<()>)>> = const { RefCell::new(Vec::new()) };
}

/// Where a component that opens popups is: its window and its bounds there.
#[derive(Clone, Copy, PartialEq)]
struct Opener(WindowId, Bounds<Pixels>);

/// The openers of the popups, for [`opens_popup`].
#[derive(Default)]
struct Openers {
    /// The one that was pressed last, and when it was pressed or let go last (`PopupImplUtil.getClickSourceFromLastInputEvent`).
    pressed: Option<(Opener, Instant)>,
    /// Those of the popups that show now.
    showing: Vec<Opener>,
    /// The one of the popup that closed last, and when: the press that closed it comes only after that.
    closed: Option<(Opener, Instant)>,
}

/// How long after the press or the click a popup still counts as opened by it.
const OPENS_WITHIN: Duration = Duration::from_millis(1000);
/// How long after a popup closed a press can be the one that closed it.
const CLOSED_WITHIN: Duration = Duration::from_millis(150);

thread_local! {
    static OPENERS: RefCell<Openers> = RefCell::default();
}

impl Openers {
    /// Whether a press at `position` in `window` only closes the popup that the component there has opened.
    fn closes(&self, window: WindowId, position: Point<Pixels>) -> bool {
        let is_there = |opener: &Opener| opener.0 == window && opener.1.contains(&position);
        self.showing.iter().any(is_there) || self.closed.is_some_and(|(closed, at)| is_there(&closed) && at.elapsed() < CLOSED_WITHIN)
    }
}

/// Has a press on `element`, which opens a popup, only close the popup while that shows, rather than open it again
/// (`StackingPopupDispatcherImpl.needStopFurtherEventProcessing`).
pub fn opens_popup<E: InteractiveElement + ParentElement>(element: E) -> E {
    let bounds = Rc::new(Cell::new(Bounds::default()));
    let (painted, released) = (bounds.clone(), bounds.clone());
    element
        .child(gpui::canvas(move |area, _, _| painted.set(area), |_, _, _, _| {}).absolute().top_0().left_0().size_full())
        .capture_any_mouse_down(move |event, window, cx| {
            if event.button != MouseButton::Left {
                return;
            }
            let own = window.window_handle().window_id();
            let closes = OPENERS.with_borrow_mut(|openers| {
                let closes = !event.modifiers.modified() && openers.closes(own, event.position);
                openers.pressed = (!closes).then(|| (Opener(own, bounds.get()), Instant::now()));
                openers.closed = None;
                closes
            });
            if closes {
                cx.stop_propagation();
                window.prevent_default();
            }
        })
        .capture_any_mouse_up(move |_, window, _| {
            let own = Opener(window.window_handle().window_id(), released.get());
            OPENERS.with_borrow_mut(|openers| {
                if let Some((_, at)) = openers.pressed.as_mut().filter(|(opener, _)| *opener == own) {
                    *at = Instant::now();
                }
            });
        })
}

/// Whether the press that is now let go was on the opener with these `bounds`, and it didn't only close its popup. Of an opener in this
/// one, such as a toolbar's button in its cell, it takes the press over: the popup is then this one's.
pub(crate) fn takes_press(bounds: Bounds<Pixels>, window: &Window) -> bool {
    let own = window.window_handle().window_id();
    OPENERS.with_borrow_mut(|openers| {
        let is_within = |opener: &Opener| opener.0 == own && opener.1.union(&bounds) == bounds;
        let Some((opener, _)) = openers.pressed.as_mut().filter(|(opener, _)| is_within(opener)) else { return false };
        opener.1 = bounds;
        true
    })
}

/// Held while a popup with the focus shows, for its owner to stay active.
pub struct Owned {
    owner: WindowId,
    opener: Option<Opener>,
    _hover: Option<HoverRest>,
}

impl Owned {
    pub fn by(owner: &Window) -> Self {
        let owner = owner.window_handle().window_id();
        OWNERS.with_borrow_mut(|owners| owners.push(owner));
        let opener = OPENERS.with_borrow_mut(|openers| {
            let pressed = openers.pressed.take().filter(|(opener, at)| opener.0 == owner && at.elapsed() < OPENS_WITHIN);
            let opener = pressed.map(|(opener, _)| opener);
            openers.showing.extend(opener);
            opener
        });
        Self { owner, opener, _hover: Some(HoverRest::within(owner)) }
    }

    /// [`Self::by`] for a popup that a press elsewhere leaves open (`isCancelOnClickOutside`).
    pub fn staying(owner: &Window) -> Self {
        OPENERS.with_borrow_mut(|openers| openers.pressed = None);
        Self::step_of(owner)
    }

    /// [`Self::by`] for a popup beside which its owner goes on being used, as the list that it is a step of.
    pub(crate) fn step_of(owner: &Window) -> Self {
        Self { _hover: None, ..Self::by(owner) }
    }

    /// [`Self::by`] for a popup that shows already and gets the focus now.
    fn now_by(owner: WindowId) -> Self {
        OWNERS.with_borrow_mut(|owners| owners.push(owner));
        Self { owner, opener: None, _hover: None }
    }

    /// Held by the popup's content while that shows in `window`.
    pub fn hold_in<T: 'static>(self, window: &mut Window, cx: &mut Context<T>) {
        let held = move |_: &mut T, _: &mut Window, _: &mut Context<T>| _ = &self;
        cx.observe_window_activation(window, held).detach();
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        if let Some(opener) = self.opener {
            OPENERS.with_borrow_mut(|openers| {
                if let Some(index) = openers.showing.iter().position(|showing| *showing == opener) {
                    openers.showing.remove(index);
                }
                openers.closed = Some((opener, Instant::now()));
            });
        }
        OWNERS.with_borrow_mut(|owners| {
            if let Some(index) = owners.iter().position(|owner| *owner == self.owner) {
                owners.remove(index);
            }
        });
        if !owns_popup(self.owner) {
            let waiting = WAITING.with_borrow_mut(|waiting| waiting.extract_if(.., |(owner, _)| *owner == self.owner).collect::<Vec<_>>());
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
            cx.background_executor().timer(FOCUS_SETTLES).await;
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

/// The focus of a popup that shows without it, leaving it with its owner, and takes it with a press in it: one that doesn't
/// request it, though its window could have it (`Window.setFocusableWindowState` once it shows).
pub struct FocusedByPress {
    owner: WindowId,
    pub focus: FocusHandle,
    was_pressed: bool,
}

impl FocusedByPress {
    pub fn new(owner: WindowId, cx: &App) -> Self {
        Self { owner, focus: cx.focus_handle(), was_pressed: false }
    }

    /// A press in the popup's `window`. `close` is called once the popup has lost the focus it gets, unless it `stays` open for a
    /// popup of its own.
    pub fn press<T: 'static>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<T>,
        stays: impl Fn(&T, &App) -> bool + Copy + 'static,
        close: impl Fn(&mut T, &mut Context<T>) + Copy + 'static,
    ) {
        if !std::mem::replace(&mut self.was_pressed, true) {
            close_on_focus_lost(Owned::now_by(self.owner), window, cx, stays, close);
        }
        if !window.is_window_active() {
            window.activate_window();
        }
        window.focus(&self.focus, cx);
    }
}

/// How long it takes at most for the focus to settle in another window.
const FOCUS_SETTLES: Duration = Duration::from_millis(50);

/// Has `close` called once `window` has lost the focus, but not to the popup of its own that `has_focus` tells of
/// ([`FocusedByPress`]).
pub fn close_unless_focused<T: 'static>(
    window: &mut Window,
    cx: &mut Context<T>,
    has_focus: impl Fn(&T, &mut App) -> bool + Copy + 'static,
    close: impl Fn(&mut T, &mut Context<T>) + Copy + 'static,
) -> gpui::Subscription {
    cx.observe_window_activation(window, move |_, window, cx| {
        if window.is_window_active() {
            return;
        }
        // Which window has the focus is known once that settles.
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(FOCUS_SETTLES).await;
            this.update_in(cx, |this, window, cx| {
                if !window.is_window_active() && !has_focus(this, cx) {
                    close(this, cx);
                }
            })
            .ok();
        })
        .detach();
    })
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

/// Closes `window`, whose root is `content`, with its owner, as Java disposes of the windows that a window owns.
pub fn close_with<V: 'static>(owner: AnyWindowHandle, window: &Window, content: &gpui::Entity<V>, cx: &mut App) {
    let (owner, own) = (owner.window_id(), window.window_handle());
    let close = move |cx: &mut App| cx.defer(move |cx| drop(own.update(cx, |_, window, _| window.remove_window())));
    if !cx.windows().iter().any(|window| window.window_id() == owner) {
        // It closed before this one was open.
        return close(cx);
    }
    let owner_closed = cx.on_window_closed(move |cx, closed| {
        if closed == owner {
            close(cx);
        }
    });
    cx.observe_release(content, move |_, _| drop(owner_closed)).detach();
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

/// `WindowManager.setAlphaModeRatio`: how much a whole window covers, its shadow included, from 0 to 1. False where only what is in it
/// can fade.
pub fn set_opacity(window: &Window, opacity: f32) -> bool {
    #[cfg(target_os = "macos")]
    if let Some(native) = crate::drag_image::native_window(window) {
        if native.alphaValue() != f64::from(opacity) {
            native.setAlphaValue(f64::from(opacity));
        }
        return true;
    }
    let _ = (window, opacity);
    false
}

/// `setFocusable(false)`: makes a newly opened popup window unable to take the focus from its owner.
pub fn make_unfocusable(window: &Window) {
    crate::drag_image::make_unfocusable(window);
}

/// Makes a newly opened window a heavyweight popup's: borderless with the system's shadow,
/// rounded as `corner` says, and given `border` (the popup's border color when it shows one) as
/// the runtime gives it. Windows 10 and X11 have neither round corners nor such a border.
pub fn configure(window: &Window, corner: PopupCornerType, border: Option<Hsla>, cx: &App) {
    configure_mouse(window, corner, border, false, cx)
}

/// [`configure`] for a window that, when `click_through`, leaves the mouse to what is under it.
pub(crate) fn configure_mouse(window: &Window, corner: PopupCornerType, border: Option<Hsla>, click_through: bool, cx: &App) {
    let radius = (corner != PopupCornerType::None).then(|| corner_radius(corner, cx));
    crate::drag_image::make_popup(window, radius, true, click_through, cx);
    if let Some((popups, radius)) = wayland_popups(cx).zip(radius) {
        (popups.round_corners)(window.window_handle(), px(radius * crate::ide_scale::factor()), border);
    } else if let Some(popups) = LINUX_POPUPS.get() {
        // `WindowRoundedCornersManager.isAvailable`: IntelliJ's runtime can't round windows on X11. Undecorated dialogs would
        // have the corners of a frame.
        (popups.round_corners)(window.window_handle(), px(0.), None);
    }
    // On Windows one without a border color of its own has the popups' (`AbstractPopup.show`).
    let border = border.or_else(|| (cfg!(target_os = "windows") && corner != PopupCornerType::None).then(|| default_border(cx)));
    if let Some(color) = border.filter(|_| window_draws_border(cx)) {
        crate::drag_image::border_layer(window, 1., color);
    }
}

/// A popup's window that shows without the focus and that can move and change its size while it shows.
pub struct PopupHost(std::rc::Rc<RefCell<HostState>>);

type OpenWindow = dyn Fn(Bounds<Pixels>, &mut App) -> gpui::Task<anyhow::Result<AnyWindowHandle>>;

struct HostState {
    window: Option<gpui::AnyWindowHandle>,
    /// Opens another window with the same content.
    open: std::rc::Rc<OpenWindow>,
    /// Where it should be, and where its window has been put.
    bounds: Bounds<Pixels>,
    shown: Bounds<Pixels>,
    opening: bool,
    closed: bool,
}

impl PopupHost {
    /// Shows `content` at `bounds` on the screen, which have the room for a border the content draws
    /// ([`default_content_border`]), as a popup of `owner`'s.
    pub fn open<V: gpui::Render + 'static>(
        content: gpui::Entity<V>,
        bounds: Bounds<Pixels>,
        owner: Option<AnyWindowHandle>,
        cx: &mut App,
    ) -> Self {
        Self::open_with_border(content, bounds, root_border(cx), owner, cx)
    }

    /// One that can take the focus, as [`FocusedByPress`] does.
    pub fn open_focusable<V: gpui::Render + 'static>(
        content: gpui::Entity<V>,
        bounds: Bounds<Pixels>,
        owner: Option<AnyWindowHandle>,
        cx: &mut App,
    ) -> Self {
        Self::open_as(content, bounds, root_border(cx), true, owner, cx)
    }

    /// One with a border of its own color.
    pub fn open_with_border<V: gpui::Render + 'static>(
        content: gpui::Entity<V>,
        bounds: Bounds<Pixels>,
        border: Option<Hsla>,
        owner: Option<AnyWindowHandle>,
        cx: &mut App,
    ) -> Self {
        Self::open_as(content, bounds, border, false, owner, cx)
    }

    fn open_as<V: gpui::Render + 'static>(
        content: gpui::Entity<V>,
        bounds: Bounds<Pixels>,
        border: Option<Hsla>,
        focusable: bool,
        owner: Option<AnyWindowHandle>,
        cx: &mut App,
    ) -> Self {
        let open = move |bounds, cx: &mut App| {
            let options = gpui::WindowOptions {
                window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
                titlebar: None,
                focus: false,
                kind: kind_in(owner),
                is_movable: false,
                is_resizable: false,
                is_minimizable: false,
                window_background: gpui::WindowBackgroundAppearance::Transparent,
                ..Default::default()
            };
            let content = content.clone();
            let task = cx.open_window(options, move |window, cx| {
                configure(window, PopupCornerType::RoundedWindow, border, cx);
                if !focusable {
                    make_unfocusable(window);
                }
                if let Some(owner) = owner {
                    close_with(owner, window, &content, cx);
                }
                content
            });
            cx.spawn(async move |_| task.await.map(Into::into))
        };
        let state = HostState { window: None, open: std::rc::Rc::new(open), bounds, shown: bounds, opening: false, closed: false };
        let host = Self(std::rc::Rc::new(RefCell::new(state)));
        host.open_window(cx);
        host
    }

    /// Opens a window where the popup should be now, in place of the one that shows.
    fn open_window(&self, cx: &mut App) {
        let (open, bounds) = {
            let mut state = self.0.borrow_mut();
            state.opening = true;
            state.shown = state.bounds;
            (state.open.clone(), state.bounds)
        };
        let task = open(bounds, cx);
        let host = Self(self.0.clone());
        cx.spawn(async move |cx| {
            let opened = task.await;
            let (before, closed) = {
                let mut state = host.0.borrow_mut();
                state.opening = false;
                let Ok(window) = opened else { return };
                (state.window.replace(window).zip(Some(window)), state.closed)
            };
            cx.update(|cx| {
                if let Some((before, window)) = before {
                    // The new one has something to show by then.
                    let close = move |_: &mut Window, cx: &mut App| {
                        cx.defer(move |cx| drop(before.update(cx, |_, window, _| window.remove_window())));
                    };
                    window.update(cx, |_, window, _| window.on_next_frame(close)).ok();
                }
                if closed { host.close(cx) } else { host.follow(cx) }
            });
        })
        .detach();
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
            let Some(window) = state.window.filter(|_| from != to && !state.opening) else { return };
            state.shown = to;
            (window, from, to)
        };
        let host = Self(self.0.clone());
        // The window may be what asks for it.
        cx.defer(move |cx| {
            let stays = window.update(cx, |_, window, cx| {
                let stays = from.origin != to.origin && is_placed_by_system(window, cx);
                if !stays {
                    crate::window_mouse::move_window(window, from, to, cx);
                }
                stays
            });
            if stays.unwrap_or(false) && !host.0.borrow().closed {
                host.open_window(cx);
            }
        });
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

/// The size that a popup gave its window last, to tell the user's own changes from it. On Linux a window has its new size a while
/// after it was given, and may hear of an earlier one until then.
#[derive(Clone, Copy, Debug)]
pub struct GivenSize {
    size: Size<f32>,
    is_there: bool,
}

impl GivenSize {
    /// `now` is the size that the window has.
    pub fn new(size: Size<f32>, now: Size<f32>) -> Self {
        Self { size, is_there: is_same_size(size, now) }
    }

    pub fn size(&self) -> Size<f32> {
        self.size
    }

    /// Whether the user made it `now` large.
    pub fn is_changed(&mut self, now: Size<f32>) -> bool {
        if is_same_size(self.size, now) {
            self.is_there = true;
            return false;
        }
        if self.is_there {
            self.size = now;
        }
        self.is_there
    }
}

/// Up to the rounding to whole pixels of the screen.
fn is_same_size(one: Size<f32>, other: Size<f32>) -> bool {
    (one.width - other.width).abs() < 1. && (one.height - other.height).abs() < 1.
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext as _, Entity, StatefulInteractiveElement as _};

    #[test]
    fn a_popup_goes_beside_another_where_it_fits() {
        let area = |x: f32, y: f32, width: f32, height: f32| Bounds::new(point(px(x), px(y)), gpui::size(px(width), px(height)));
        let sides = [Side::Right, Side::Left, Side::Bottom];
        let (search, screen) = (area(550., 274., 700., 600.), area(0., 30., 1800., 1065.));
        let place = |width, height, screen| beside(search, &sides, gpui::size(px(width), px(height)), screen);
        assert_eq!(place(500., 300., screen), area(1255., 274., 500., 300.));
        assert_eq!(place(585., 212., screen), area(550., 879., 585., 212.));
        assert_eq!(place(540., 212., area(0., 30., 1700., 1065.)), area(5., 274., 540., 212.));
        // Nowhere: under it is the most width.
        assert_eq!(place(900., 300., screen), area(550., 879., 900., 216.));
        // With as much on both sides, the left.
        assert_eq!(beside(search, &sides[..2], gpui::size(px(900.), px(300.)), screen), area(0., 274., 545., 300.));
    }

    #[test]
    fn only_the_user_changes_a_given_size() {
        let (compact, whole, own) = (gpui::size(700., 88.), gpui::size(700., 600.), gpui::size(800., 500.));
        let mut given = GivenSize::new(whole, compact);
        // The compact size is still on its way.
        assert!(!given.is_changed(compact));
        assert!(!given.is_changed(gpui::size(700.4, 600.)));
        assert!(given.is_changed(own));
        assert_eq!(given.size(), own);
        assert!(!given.is_changed(own));
        assert!(GivenSize::new(compact, compact).is_changed(own));
    }

    #[test]
    fn a_popup_goes_beside_another() {
        let rect = |x: f32, y: f32, w: f32, h: f32| Bounds::new(point(px(x), px(y)), gpui::size(px(w), px(h)));
        let screen = rect(0., 30., 1000., 700.);
        let placed = |other, w: f32, h: f32| beside(other, &[Side::Right, Side::Left], gpui::size(px(w), px(h)), screen);
        assert_eq!(placed(rect(100., 200., 200., 100.), 300., 50.), rect(305., 200., 300., 50.));
        assert_eq!(placed(rect(700., 200., 200., 100.), 300., 50.), rect(395., 200., 300., 50.));
        // Too wide for both: cut at the wider side.
        assert_eq!(placed(rect(500., 200., 200., 100.), 600., 50.), rect(0., 200., 495., 50.));
        assert_eq!(placed(rect(100., 200., 200., 100.), 900., 50.), rect(305., 200., 695., 50.));
        // Too tall: it stays at the other's top.
        assert_eq!(placed(rect(100., 700., 200., 20.), 300., 50.), rect(305., 700., 300., 30.));
    }

    /// As measured in a build of the original on macOS, whose screen ends at 1095.
    #[gpui::test]
    fn a_popup_that_does_not_fit_below_the_caret_goes_over_its_line(cx: &mut gpui::TestAppContext) {
        let screen = Bounds::new(point(px(0.), px(30.)), gpui::size(px(1800.), px(1065.)));
        for (theme, dark) in [("Islands Light", 0.), ("Islands Dark", 2.)] {
            cx.update(|cx| {
                crate::init(theme, cx).expect("the theme");
                let border = taken_over_border(cx);
                assert!(!cfg!(target_os = "macos") || border == dark);
                let place = |line_top: f32, height: f32, title: f32| {
                    let below = point(px(657.), px(line_top + 22.));
                    let at = best_place(below, px(line_top), gpui::size(120., height), title, Some(screen), cx);
                    assert_eq!(at.x, px(657.));
                    f32::from(at.y)
                };
                assert_eq!(place(876., 119., 39.), 898.);
                assert_eq!(place(916., 119., 39.), 758. - border);
                assert_eq!(place(916., 88., 0.), 938.);
                assert_eq!(place(952., 71., 39.), 974.);
                assert_eq!(place(996., 71., 39.), 886. - border);
                // Neither above nor below: up to the end of the screen.
                assert_eq!(place(300., 800., 39.), 1095. - 839. - border);
                assert_eq!(f32::from(over(point(px(0.), px(971.)), gpui::size(181., 95.), cx).y), 876. - border);
            });
        }
    }

    /// A button that opens a popup, how often it did, and the popup while that shows.
    #[derive(Default)]
    struct Button {
        opened: usize,
        popup: Option<Owned>,
    }

    impl gpui::Render for Button {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let open = cx.listener(|this: &mut Self, _: &gpui::ClickEvent, window, _| {
                this.opened += 1;
                this.popup = Some(Owned::by(window));
            });
            div().size_full().child(opens_popup(div().id("button").relative().size(px(40.))).on_click(open))
        }
    }

    #[gpui::test]
    fn a_press_on_the_opener_only_closes_its_popup(cx: &mut gpui::TestAppContext) {
        let (button, mut cx) = cx.add_window_view(|_, _| Button::default());
        let cx = &mut cx;
        let click = |cx: &mut gpui::VisualTestContext| {
            cx.simulate_click(point(px(20.), px(20.)), gpui::Modifiers::none());
            button.read_with(cx, |button, _| button.opened)
        };
        assert_eq!(click(cx), 1);
        // The press comes before the popup closes.
        assert_eq!(click(cx), 1);
        // The popup has closed by the press, which comes after that.
        button.update(cx, |button, _| button.popup = None);
        assert_eq!(click(cx), 1);
        assert_eq!(click(cx), 2);
        // It has closed on its own, some time before.
        button.update(cx, |button, _| button.popup = None);
        std::thread::sleep(CLOSED_WITHIN);
        assert_eq!(click(cx), 3);
    }

    #[gpui::test]
    fn a_popup_closes_with_its_owner(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let open = |cx: &mut gpui::TestAppContext| {
            let owner = cx.add_window(|_, _| Button::default());
            let bounds = Bounds::new(point(px(10.), px(10.)), gpui::size(px(50.), px(20.)));
            let content = cx.new(|_| Button::default());
            let host = cx.update(|cx| PopupHost::open(content, bounds, Some(owner.into()), cx));
            (owner, host)
        };
        let (owner, _host) = open(cx);
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 2);
        owner.update(cx, |_, window, _| window.remove_window()).unwrap();
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 0);
        // Also if the owner is gone before the popup is there.
        let (owner, _host) = open(cx);
        owner.update(cx, |_, window, _| window.remove_window()).unwrap();
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 0);
    }

    /// A toolbar's cell that opens a popup under itself, around a button that is an opener too.
    struct Cell(Entity<Button>);

    impl gpui::Render for Cell {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let opened = self.0.clone();
            let icon = crate::ActionButton::new("icon", "expui/general/settings.svg").size(px(30.));
            let cell = crate::with_bounds(div().p(px(5.)).child(icon), move |_, window, cx| {
                opened.update(cx, |this, _| {
                    this.opened += 1;
                    this.popup = Some(Owned::by(window));
                });
            });
            div().size_full().flex().items_start().child(cell)
        }
    }

    #[gpui::test]
    fn an_opener_in_another_leaves_it_the_press(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (cell, mut cx) = cx.add_window_view(|_, cx| Cell(cx.new(|_| Button::default())));
        let cx = &mut cx;
        let button = cell.read_with(cx, |cell, _| cell.0.clone());
        let click = |at: f32, cx: &mut gpui::VisualTestContext| {
            cx.simulate_click(point(px(at), px(20.)), gpui::Modifiers::none());
            button.read_with(cx, |button, _| button.opened)
        };
        let (middle, edge) = (20., 2.);
        assert_eq!(click(middle, cx), 1);
        // The whole cell has opened it.
        assert_eq!(click(edge, cx), 1);
        assert_eq!(click(middle, cx), 1);
        button.update(cx, |button, _| button.popup = None);
        std::thread::sleep(CLOSED_WITHIN);
        assert_eq!(click(edge, cx), 2);
    }
}
