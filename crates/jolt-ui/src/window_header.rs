// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/WindowButtonsConfiguration.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/X11UiUtil.java (the desktop's settings)
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/IdeRootPaneBorderHelper.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/customFrameDecorations/frameButtons/LinuxFrameButton.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/customFrameDecorations/frameButtons/LinuxCustomFrameButtons.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/customFrameDecorations/frameButtons/LinuxResizableCustomFrameButtons.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/customFrameDecorations/header/CustomHeader.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/customFrameDecorations/header/CustomWindowHeaderUtil.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/customFrameDecorations/header/DefaultFrameHeader.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/customFrameDecorations/header/DialogHeader.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/customFrameDecorations/header/FrameHeader.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/customFrameDecorations/header/toolbar/ToolbarFrameHeader.kt (the places)
// - platform/platform-impl/src/com/intellij/ui/WindowMoveListener.java
// - platform/util/ui/src/com/intellij/util/ui/UnixDesktopEnv.java

//! The header of a window whose title bar isn't the system's: its icon, its title, and the buttons that minimize, maximize
//! and close it. On macOS the system draws the buttons, so nothing here shows there.
//!
//! On Windows every frame and dialog has such a header. The buttons themselves come from the runtime in IntelliJ, not from
//! its own code, so here they follow Windows' own: the system's icon font, and the sizes and colors of its title bars
//! (<https://learn.microsoft.com/windows/apps/design/basics/titlebar-design> and WinUI's theme resources), but the hover
//! color, which IntelliJ sets.
//!
//! On Linux only the project's frame has one (`hideNativeLinuxTitle`). The rest keep the window manager's, unless it has
//! none, as GNOME on Wayland.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use gpui::{
    AnyElement, App, Context, Decorations, Div, Entity, Global, Hsla, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, ParentElement, Pixels, Render, RenderImage, SharedString, Stateful, StatefulInteractiveElement, Styled, Tiling, Window,
    WindowButton, WindowControlArea, WindowDecorations, WindowId, div, prelude::FluentBuilder as _, px,
};
use jolt_theme::Size;

use crate::current_theme::main_toolbar;
use crate::help_tooltip::HelpTooltip;
use crate::popup_menu::{ActionTexts, ContextMenu, MenuEntry, MenuIcon, MenuItem};
use crate::{ActiveTheme, Theme, icon};

/// `CustomHeader.H`.
const H: f32 = 12.;
/// `loadSmallApplicationIcon(size = 16)`: the room that IntelliJ's icon takes.
const ICON_ROOM: f32 = 16.;
/// Jolt's is larger, in the middle of the same room: at 16 pixels the logo's lines are only a pixel high.
const PRODUCT_ICON: f32 = 24.;
/// How far it reaches over that room at each side.
const ICON_OVERHANG: f32 = (PRODUCT_ICON - ICON_ROOM) / 2.;
/// `CustomHeader.V`: the border above and below the icon in its label, except in dialogs.
const V: f32 = 5.;
/// `ToolbarFrameHeader.updateHeaderContentBorder`: before the content, with the buttons at its right and at its left.
const CONTENT_LEFT: (f32, f32) = (16., 4.);
/// The sides of `ToolbarFrameHeader.createToolbarPlaceholder`.
const PLACEHOLDER_SIDE: f32 = 4.;
/// The width of a title bar's button: a third of the room that IntelliJ's runtime reports for the three of them on
/// Windows 11 (`CustomTitleBar.getRightInset`: 141).
const WINDOWS_BUTTON: f32 = 47.;
/// The size of its icon.
const WINDOWS_GLYPH: f32 = 10.;

const ALL_BUTTONS: [WindowButton; 3] = [WindowButton::Minimize, WindowButton::Maximize, WindowButton::Close];
/// How long the first window waits for the desktop's settings at most.
const DESKTOP_WAIT: Duration = Duration::from_millis(500);

/// Whose buttons a header has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Windows,
    /// `LinuxFrameButton.IconPack`.
    Gnome,
    Kde,
}

/// `WindowButtonsConfiguration.State`: the buttons, and the side that all of them are at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Buttons {
    pub right: bool,
    pub buttons: Vec<WindowButton>,
}

impl Default for Buttons {
    fn default() -> Self {
        Self { right: true, buttons: ALL_BUTTONS.to_vec() }
    }
}

impl Buttons {
    /// `parseFromString`: GNOME's setting, as `appmenu:minimize,close`. Buttons at both sides all go to the right.
    pub fn parse(setting: &str) -> Option<Self> {
        let sides: Vec<&str> = setting.split(':').collect();
        let [left, right] = sides[..] else { return None };
        let side = |names: &str| -> Vec<WindowButton> {
            let button = |name| ALL_BUTTONS.into_iter().find(|button| button.id() == name);
            names.split(',').filter_map(button).collect()
        };
        let (mut buttons, right) = (side(left), side(right));
        let is_right = buttons.is_empty() || !right.is_empty();
        buttons.extend(right);
        let has_twice = buttons.iter().enumerate().any(|(i, button)| buttons[..i].contains(button));
        (!has_twice).then_some(Self { right: is_right, buttons })
    }
}

/// What the desktop is set to have.
#[derive(Default)]
struct DesktopSettings {
    /// `LinuxIconThemeConfiguration`.
    icon_theme: Option<String>,
    /// `WindowButtonsConfiguration`.
    buttons: Option<Buttons>,
}

impl DesktopSettings {
    fn read() -> Self {
        let icon_theme = desktop_setting("org.gnome.desktop.interface", "icon-theme");
        // `X11UiUtil.getWindowButtonsConfig`: other desktops don't set it, and it has only the close button then.
        let sets_buttons = DesktopEnv::current() != DesktopEnv::Other;
        let buttons = sets_buttons.then(|| desktop_setting("org.gnome.desktop.wm.preferences", "button-layout")).flatten();
        Self { icon_theme, buttons: buttons.and_then(|setting| Buttons::parse(&setting)) }
    }
}

type Closer = Rc<dyn Fn(&mut Window, &mut App) -> bool>;

/// What the headers of all windows share.
#[derive(Default)]
struct Headers {
    /// The app's icon, for screens of the usual and of twice the density.
    icon: Option<[Arc<RenderImage>; 2]>,
    desktop: DesktopSettings,
    /// Until `desktop` is there.
    reading_desktop: Option<Receiver<DesktopSettings>>,
    /// Whether a dialog had to have a header here, as the window manager has none for it (see [`expect_titled`]).
    draws_titles: bool,
    /// What closing a window asks first.
    closers: HashMap<WindowId, Closer>,
    /// Another system's header, to look at while developing.
    imitated: Option<(Option<Look>, Buttons)>,
}

impl Global for Headers {}

fn headers(cx: &App) -> Option<&Headers> {
    cx.try_global::<Headers>()
}

/// Takes the app's icon as PNGs of 24 and 48 pixels, and starts to read the desktop's settings.
pub fn init(icons: [&[u8]; 2], cx: &mut App) {
    let [Some(small), Some(large)] = icons.map(crate::icon::png_image) else { return log::error!("cannot read the app's icon") };
    cx.default_global::<Headers>().icon = Some([small, large]);
    if cfg!(target_os = "linux") {
        let (sender, receiver) = std::sync::mpsc::channel();
        cx.default_global::<Headers>().reading_desktop = Some(receiver);
        std::thread::spawn(move || sender.send(DesktopSettings::read()));
    }
}

/// Has all windows show the header of another system; none is a Linux desktop whose windows keep the title bar they get.
pub fn imitate(look: Option<Look>, buttons: Buttons, cx: &mut App) {
    cx.default_global::<Headers>().imitated = Some((look, buttons));
}

/// `X11UiUtil.exec` with `gsettings get`, without the quotes.
fn desktop_setting(schema: &str, key: &str) -> Option<String> {
    let output = std::process::Command::new("gsettings").args(["get", schema, key]).output().ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    let text = text.trim();
    let text = text.strip_prefix('\'').and_then(|text| text.strip_suffix('\'')).unwrap_or(text);
    (output.status.success() && !text.is_empty()).then(|| text.to_owned())
}

/// `UnixDesktopEnv`, as far as it matters here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DesktopEnv {
    Gnome,
    Kde,
    Other,
}

impl DesktopEnv {
    /// `UnixDesktopEnv.getDesktop`, from `XDG_CURRENT_DESKTOP`, `GDMSESSION`, and whether there is a `KDE_FULL_SESSION`.
    fn of(desktop: Option<&str>, gdm_session: Option<&str>, kde_session: bool) -> Self {
        /// Of the names that a desktop's may contain, the longest goes first: Budgie is no GNOME, but Ubuntu's is one.
        const NAMES: &[&str] = &[
            "Budgie:GNOME",
            "X-Cinnamon",
            "Hyprland",
            "Pantheon",
            "Deepin",
            "GNOME",
            "Unity",
            "LXDE",
            "LXQt",
            "MATE",
            "XFCE",
            "sway",
            "KDE",
            "i3",
        ];
        match desktop.and_then(|desktop| NAMES.iter().find(|name| desktop.contains(**name))) {
            Some(&"GNOME") => Self::Gnome,
            Some(&"KDE") => Self::Kde,
            Some(_) => Self::Other,
            None if gdm_session.is_some_and(|session| session.contains("gnome")) => Self::Gnome,
            None if kde_session => Self::Kde,
            None => Self::Other,
        }
    }

    fn current() -> Self {
        static CURRENT: std::sync::OnceLock<DesktopEnv> = std::sync::OnceLock::new();
        *CURRENT.get_or_init(|| {
            let gdm_session = std::env::var("GDMSESSION").ok();
            Self::of(desktop().as_deref(), gdm_session.as_deref(), std::env::var_os("KDE_FULL_SESSION").is_some())
        })
    }
}

/// `LinuxFrameButton.updateIconTheme`.
fn icon_pack(icon_theme: Option<&str>, desktop: DesktopEnv) -> Look {
    let theme = icon_theme.unwrap_or_default().to_lowercase();
    if ["adwaita", "yaru"].iter().any(|similar| theme.starts_with(similar)) {
        Look::Gnome
    } else if theme.starts_with("breeze") || desktop == DesktopEnv::Kde {
        Look::Kde
    } else {
        Look::Gnome
    }
}

/// `hideNativeLinuxTitleNotSupportedReason`, less what only concerns Java: whether the frame can go without the window
/// manager's title bar. `mergeMainMenuWithWindowTitle` isn't an option yet, so it is as by default.
fn can_hide_native_title(wayland: bool, wsl: bool, desktop: Option<&str>) -> bool {
    /// `X11UiUtil.TILE_WM`.
    const TILING: &[&str] = &[
        "awesome",
        "bspwm",
        "cagebreak",
        "compiz",
        "dwl",
        "dwm",
        "frankenwm",
        "herbstluftwm",
        "hyprland",
        "i3",
        "ion",
        "larswm",
        "leftwm",
        "notion",
        "qtile",
        "ratpoison",
        "river",
        "snapwm",
        "spectrwm",
        "stumpwm",
        "sway",
        "wmii",
        "xmonad",
    ];
    wayland || !wsl && desktop.is_some_and(|desktop| !TILING.contains(&desktop.to_lowercase().as_str()))
}

fn desktop() -> Option<String> {
    std::env::var("XDG_CURRENT_DESKTOP").ok()
}

/// What to ask the system for in the options of a project's frame. IntelliJ shows the buttons of the last time until the
/// desktop's settings are read; here the first frame waits, as they take some milliseconds.
pub fn frame_decorations(cx: &mut App) -> Option<WindowDecorations> {
    if let Some(reading) = cx.default_global::<Headers>().reading_desktop.take() {
        match reading.recv_timeout(DESKTOP_WAIT) {
            Ok(desktop) => cx.default_global::<Headers>().desktop = desktop,
            Err(error) => log::warn!("the desktop's settings aren't there: {error}"),
        }
    }
    let (wayland, wsl) = (cx.compositor_name() == "Wayland", std::env::var_os("WSL_DISTRO_NAME").is_some());
    cfg!(any(target_os = "linux", target_os = "freebsd")).then(|| match can_hide_native_title(wayland, wsl, desktop().as_deref()) {
        true => WindowDecorations::Client,
        false => WindowDecorations::Server,
    })
}

/// Whose buttons the window's header has; none where the system draws its title bar, and in full screen.
fn look(window: &Window, cx: &App) -> Option<Look> {
    if window.is_fullscreen() {
        return None;
    }
    if let Some((look, _)) = headers(cx).and_then(|headers| headers.imitated.as_ref()) {
        return *look;
    }
    if cfg!(target_os = "windows") {
        return Some(Look::Windows);
    }
    let is_own = cfg!(any(target_os = "linux", target_os = "freebsd")) && matches!(window.window_decorations(), Decorations::Client { .. });
    is_own.then(|| icon_pack(headers(cx).and_then(|headers| headers.desktop.icon_theme.as_deref()), DesktopEnv::current()))
}

/// `IdeFrameDecorator.isCustomDecorationActive`: whether Jolt draws the windows' title bars, as on Windows. It doesn't in full
/// screen, but this is still so there.
pub fn is_custom(cx: &App) -> bool {
    match headers(cx).and_then(|headers| headers.imitated.as_ref()) {
        Some((look, _)) => *look == Some(Look::Windows),
        None => cfg!(target_os = "windows"),
    }
}

/// `CustomWindowHeaderUtil.isMenuButtonInToolbar`: whether the main toolbar has the menu's button in it, as the window has the
/// system's title bar but no menu bar.
pub fn is_menu_in_toolbar(window: &Window, cx: &App) -> bool {
    match headers(cx).and_then(|headers| headers.imitated.as_ref()) {
        Some((look, _)) => look.is_none(),
        None => cfg!(any(target_os = "linux", target_os = "freebsd")) && matches!(window.window_decorations(), Decorations::Server),
    }
}

/// Whether the windows have the main menu, as the system has no menu bar for it.
pub fn has_main_menu(cx: &App) -> bool {
    !cfg!(target_os = "macos") || imitates(cx)
}

/// Whether the window has a header of its own.
pub fn has_own(window: &Window, cx: &App) -> bool {
    look(window, cx).is_some()
}

/// The buttons of a frame, as the desktop is set to have them.
fn frame_buttons(look: Look, cx: &App) -> Buttons {
    match headers(cx).and_then(|headers| headers.imitated.as_ref()) {
        Some((_, buttons)) => buttons.clone(),
        None if look == Look::Windows => Buttons::default(),
        None => headers(cx).and_then(|headers| headers.desktop.buttons.clone()).unwrap_or_default(),
    }
}

/// `CustomWindowHeaderUtil.getPreferredWindowHeaderHeight`, for a header with a title.
fn header_height(theme: &Theme) -> Pixels {
    main_toolbar::height(theme)
}

fn button_width(look: Look, theme: &Theme) -> Pixels {
    match look {
        Look::Windows => px(WINDOWS_BUTTON),
        // `TitleButtonsPanel.setScaledPreferredSize`: as high as the header.
        Look::Gnome | Look::Kde => theme.size("TitlePane.Button.preferredSize", Size::new(47, 28)).width,
    }
}

/// The line around a window that has no frame of the system's, but in full screen and maximized. Only Linux has it. It has the
/// color of a popup's border, where IntelliJ's `Window.undecorated.border` stands out more (docs/fork-candidates.md).
pub fn border(window: &Window, cx: &App) -> Option<Hsla> {
    let look = look(window, cx).filter(|look| *look != Look::Windows);
    if look.is_none() || window.is_maximized() {
        return None;
    }
    Some(crate::popup_window::default_border(cx))
}

/// How round a window is that draws its own title bar, in the system's units: libadwaita's `--window-radius`, which GNOME's windows
/// have. IntelliJ leaves these windows square on Linux (docs/fork-candidates.md).
const CORNER_RADIUS: Pixels = px(15.);

/// The radius of the corners of a frame or dialog, in the system's units. As in libadwaita (`window.csd`) it is none while the window
/// covers the screen, maximized or in full screen, or is tiled at any side.
pub fn corner_radius(decorations: Decorations, covers_screen: bool) -> Pixels {
    match decorations {
        Decorations::Client { tiling } if !tiling.is_tiled() && !covers_screen => CORNER_RADIUS,
        _ => px(0.),
    }
}

/// Puts the line around the window on `root`, its whole content.
pub fn bordered<E: Styled + ParentElement>(root: E, window: &Window, cx: &App) -> E {
    let Some(color) = border(window, cx) else { return root };
    let root = root.border_1().border_color(color);
    let radius = corner_radius(window.window_decorations(), window.is_maximized() || window.is_fullscreen());
    if radius == px(0.) {
        return root;
    }
    // The window's corners are cut off as it is drawn. This is the line along them, which goes over the content: in the root's
    // place, whose own line it starts from.
    let corners = div().absolute().inset(px(-1.)).border_1().border_color(color).rounded(radius / crate::ide_scale::factor());
    root.child(corners)
}

/// The sides of the window that can't be dragged to resize it; none while the system has a frame of its own for that.
fn resizable_sides(window: &Window, cx: &App) -> Option<Tiling> {
    look(window, cx).filter(|look| *look != Look::Windows)?;
    Some(match window.window_decorations() {
        Decorations::Client { tiling } => tiling,
        Decorations::Server if window.is_maximized() => Tiling::tiled(),
        Decorations::Server => Tiling::default(),
    })
}

/// How wide that line is: the frame's content starts so far from its sides.
pub fn border_width(window: &Window, cx: &App) -> Pixels {
    if border(window, cx).is_some() { px(1.) } else { px(0.) }
}

/// `installLinuxResizeHandler`: the zones along the edges of a window without a frame of the system's, which resize it, if it
/// is one that can be resized. They go last in the window's root.
pub fn resize_handler(minimum: gpui::Size<Pixels>, window: &mut Window, cx: &mut App) -> Option<impl IntoElement + use<>> {
    let fixed = resizable_sides(window, cx).filter(|_| window.is_resizable())?;
    let mouse = window.use_keyed_state("window-resize-mouse", cx, |_, _| crate::window_mouse::WindowMouse::default());
    Some(crate::window_mouse::resize_zones_but(fixed, &mouse, minimum.map(f32::from)))
}

/// The room beside the main toolbar for the window's icon and its buttons, within the window's border.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Room {
    pub left: Pixels,
    pub right: Pixels,
    /// The border's width.
    pub border: Pixels,
}

/// Where the header's content is in the window (`ToolbarFrameHeader`'s `headerContent` within its border), between the window's
/// icon and its buttons, as high as the header; none without a header of its own.
pub fn frame_content(height: Pixels, window: &Window, cx: &App) -> Option<gpui::Bounds<Pixels>> {
    let room = frame_room(window, cx)?;
    let side = px(PLACEHOLDER_SIDE);
    let left = room.border + room.left - side;
    let right = window.viewport_size().width - room.border - (room.right - side);
    Some(gpui::Bounds::new(gpui::point(left, room.border), gpui::size((right - left).max(px(0.)), height)))
}

/// `ToolbarFrameHeader.fillContent`: what a frame's header keeps free; none without a header of its own.
pub fn frame_room(window: &Window, cx: &App) -> Option<Room> {
    let look = look(window, cx)?;
    let buttons = frame_buttons(look, cx);
    let width = button_width(look, cx.theme()) * buttons.buttons.len() as f32;
    let border = border_width(window, cx);
    let side = px(PLACEHOLDER_SIDE);
    Some(match buttons.right {
        true => Room { left: px(H + ICON_ROOM + CONTENT_LEFT.0) + side, right: side + width, border },
        false => Room { left: width + px(CONTENT_LEFT.1) + side, right: side, border },
    })
}

/// The icon and the buttons of a frame's header, over the room that [`frame_room`] keeps. The header must be positioned.
pub fn frame_controls(height: Pixels, background: Hsla, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let look = look(window, cx)?;
    let buttons = frame_buttons(look, cx);
    let controls = div().absolute().inset_0().flex().items_center().when(buttons.right, |controls| {
        controls
            .child(drag_area().h_full().w(px(H - ICON_OVERHANG)))
            .child(product_icon(IconLabel::Toolbar, window, cx))
            .child(drag_area().h_full().w(px(CONTENT_LEFT.0 - ICON_OVERHANG)))
    });
    let spacer = buttons.right.then(|| div().flex_1());
    let row = button_row(look, &buttons.buttons, height, background, window, cx);
    Some(controls.children(spacer).child(row).into_any_element())
}

/// The header of a dialog, or of a frame with a title: its icon, its title and its buttons (`DialogHeader`,
/// `DefaultFrameHeader`). None where the system draws them.
pub fn titled(title: SharedString, is_frame: bool, window: &mut Window, cx: &mut App) -> Option<Stateful<Div>> {
    let look = look(window, cx)?;
    let buttons = if is_frame { frame_buttons(look, cx).buttons } else { vec![WindowButton::Close] };
    let active = crate::popup_window::is_active(window, cx);
    let theme = cx.theme();
    let height = header_height(theme);
    let background = title_background(theme, active);
    let foreground = match active {
        true => theme.color_or("Panel.foreground", 0xDFE1E5),
        false => theme.color_or("Label.disabledForeground", 0x5A5D63),
    };
    let row = button_row(look, &buttons, height, background, window, cx);
    let icon = product_icon(if is_frame { IconLabel::Frame } else { IconLabel::Dialog }, window, cx);
    let header = moves_window(div().id("window-header"), window, cx)
        .relative()
        .w_full()
        .h(height)
        .flex_none()
        .flex()
        .items_center()
        .bg(background)
        .child(icon)
        .child(
            drag_area()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .items_center()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_color(foreground)
                .child(title),
        )
        .child(row);
    Some(header)
}

/// The height that [`titled`] has in the window.
pub fn titled_height(window: &Window, cx: &App) -> Pixels {
    if has_own(window, cx) { header_height(cx.theme()) } else { px(0.) }
}

/// Whether another system's header shows, on macOS.
pub(crate) fn imitates(cx: &App) -> bool {
    headers(cx).is_some_and(|headers| headers.imitated.is_some())
}

/// The height that a dialog's header will have, before the window is there.
pub(crate) fn expected_titled_height(cx: &App) -> Pixels {
    let draws = cfg!(target_os = "windows") || headers(cx).is_some_and(|headers| headers.draws_titles || headers.imitated.is_some());
    if draws { header_height(cx.theme()) } else { px(0.) }
}

/// Only a dialog that is there tells that the window manager has no title bars, as GNOME on Wayland. Then it grows by the
/// height of the header it has to draw, and the next ones are expected to. Returns by how much.
pub(crate) fn expect_titled(window: &mut Window, cx: &mut App) -> Pixels {
    let missing = titled_height(window, cx) - expected_titled_height(cx);
    if missing <= px(0.) {
        return px(0.);
    }
    cx.default_global::<Headers>().draws_titles = true;
    let size = window.viewport_size();
    window.resize(gpui::size(size.width, size.height + missing));
    missing
}

/// `titlePaneBackground`.
fn title_background(theme: &Theme, active: bool) -> Hsla {
    let own = theme.color_opt("TitlePane.background");
    let inactive = theme.color_opt("TitlePane.inactiveBackground").filter(|_| !active);
    inactive.or(own).unwrap_or_else(|| theme.color_or("Panel.background", 0x2B2D30))
}

/// A part of a header that moves the window. Windows does that itself, along with what a double click, a right click and the
/// screen's edges do; elsewhere [`moves_window`] is enough.
pub fn drag_area() -> Div {
    div().when(cfg!(target_os = "windows"), |area| area.window_control_area(WindowControlArea::Drag))
}

/// Has a header move its window, and zoom it at a double click.
pub fn moves_window(header: Stateful<Div>, window: &mut Window, cx: &mut App) -> Stateful<Div> {
    if cfg!(target_os = "macos") {
        // As the system is set to.
        return header.on_mouse_down(MouseButton::Left, |event: &MouseDownEvent, window, _| match event.click_count {
            2 => window.titlebar_double_click(),
            _ => window.start_window_move(),
        });
    }
    if cfg!(target_os = "windows") {
        return header;
    }
    // `WindowMoveListener`: a drag moves it. The window manager takes the mouse from then on, so a press alone must not start
    // it, or there would be no clicks.
    let pressed = window.use_keyed_state("window-header-press", cx, |_, _| false);
    let set = |value: bool| {
        let pressed = pressed.clone();
        move |cx: &mut App| pressed.update(cx, |pressed, _| std::mem::replace(pressed, value))
    };
    let (press, release, release_out, drag) = (set(true), set(false), set(false), set(false));
    header
        .on_mouse_down(MouseButton::Left, move |_, _, cx| _ = press(cx))
        .on_mouse_up(MouseButton::Left, move |_, _, cx| _ = release(cx))
        .on_mouse_up_out(MouseButton::Left, move |_, _, cx| _ = release_out(cx))
        .on_mouse_move(move |event: &MouseMoveEvent, window, cx| {
            if event.pressed_button == Some(MouseButton::Left) && drag(cx) {
                window.start_window_move();
            }
        })
        .on_click(|event, window, _| {
            if event.click_count() == 2 {
                window.zoom_window();
            }
        })
}

/// What `closes` says is asked before the window closes, by the system or by its button here. It returns whether to close it.
pub fn on_close(window: &mut Window, cx: &mut App, closes: impl Fn(&mut Window, &mut App) -> bool + 'static) {
    let closes: Closer = Rc::new(closes);
    let open: std::collections::HashSet<_> = cx.windows().iter().map(|window| window.window_id()).collect();
    let id = window.window_handle().window_id();
    let closers = &mut cx.default_global::<Headers>().closers;
    closers.retain(|other, _| open.contains(other));
    closers.insert(id, closes.clone());
    window.on_window_should_close(cx, move |window, cx| closes(window, cx));
}

/// `CustomHeader.close`: as the system does it (`WINDOW_CLOSING`).
fn close(window: &mut Window, cx: &mut App) {
    let closer = headers(cx).and_then(|headers| headers.closers.get(&window.window_handle().window_id()).cloned());
    if closer.is_none_or(|closer| closer(window, cx)) {
        window.remove_window();
    }
}

fn perform(button: WindowButton, window: &mut Window, cx: &mut App) {
    match button {
        WindowButton::Minimize => window.minimize_window(),
        WindowButton::Maximize => window.zoom_window(),
        WindowButton::Close => close(window, cx),
    }
}

/// `LinuxFrameButton.Type`.
fn button_text(button: WindowButton, maximized: bool, cx: &App) -> SharedString {
    let key = match button {
        WindowButton::Minimize => "minimize",
        WindowButton::Maximize if maximized => "restore",
        WindowButton::Maximize => "maximize",
        WindowButton::Close => "close",
    };
    ActionTexts::message("messages.IdeBundle", &format!("window.titleButton.{key}"), &[], cx).unwrap_or_default()
}

fn button_row(look: Look, buttons: &[WindowButton], height: Pixels, background: Hsla, window: &mut Window, cx: &mut App) -> Div {
    let row = div().flex().flex_none().h(height);
    let dark = crate::color_util::is_dark(background);
    match look {
        Look::Windows => row.children(buttons.iter().map(|button| windows_button(*button, height, dark, window, cx)).collect::<Vec<_>>()),
        Look::Gnome | Look::Kde => {
            row.children(buttons.iter().map(|button| linux_button(look, *button, height, dark, window, cx)).collect::<Vec<_>>())
        }
    }
}

/// The mouse at a `LinuxFrameButton`.
#[derive(Default)]
struct ButtonMouse {
    hovered: bool,
    pressed: bool,
}

/// gpui keeps the hovered look of what the mouse was over when it left the window, and from the buttons it leaves often.
fn is_mouse_inside(window: &Window) -> bool {
    cfg!(target_os = "macos") || window.is_window_hovered()
}

/// The icon a `LinuxFrameButton` shows (`updateStyle`).
fn linux_icon(look: Look, button: WindowButton, maximized: bool, active: bool, mouse: &ButtonMouse) -> String {
    let folder = if look == Look::Kde { "kde" } else { "gnome" };
    let name = if button == WindowButton::Maximize && maximized { "restore" } else { button.id() };
    let state = match mouse {
        _ if !active => "Inactive",
        ButtonMouse { pressed: true, .. } => "Pressed",
        ButtonMouse { hovered: true, .. } => "Hover",
        _ => "",
    };
    format!("linux/theme/{folder}/{name}{state}.svg")
}

/// `LinuxFrameButton`.
fn linux_button(look: Look, button: WindowButton, height: Pixels, dark: bool, window: &mut Window, cx: &mut App) -> AnyElement {
    let maximized = window.is_maximized();
    // `SwingUtilities.getWindowAncestor(this).isActive`.
    let active = crate::popup_window::is_active(window, cx);
    let mouse = window.use_keyed_state(("window-button", button as usize), cx, |_, _| ButtonMouse::default());
    let size = px(if look == Look::Kde { 20. } else { 24. });
    let shown = ButtonMouse { hovered: mouse.read(cx).hovered && is_mouse_inside(window), pressed: mouse.read(cx).pressed };
    let mut image = icon(linux_icon(look, button, maximized, active, &shown)).size(size);
    // `IconLoader.getDarkIcon(icon, dark)`.
    if dark {
        image = image.dark();
    }
    let change = |change: fn(&mut ButtonMouse, bool), value: bool| {
        let mouse = mouse.clone();
        move |cx: &mut App| {
            mouse.update(cx, |mouse, cx| {
                change(mouse, value);
                cx.notify();
            })
        }
    };
    let hovered = mouse.clone();
    let press = change(|mouse, value| mouse.pressed = value, true);
    let mut element = div()
        .id(button.id())
        .relative()
        .w(button_width(look, cx.theme()))
        .h(height)
        .flex_none()
        // It isn't focusable, and doesn't move the window.
        .on_any_mouse_down(move |_, window, cx| {
            press(cx);
            window.prevent_default();
            cx.stop_propagation();
        });
    for other in [MouseButton::Left, MouseButton::Right, MouseButton::Middle] {
        let release = change(|mouse, value| mouse.pressed = value, false);
        let release_out = change(|mouse, value| mouse.pressed = value, false);
        element = element.on_mouse_up(other, move |_, _, cx| release(cx)).on_mouse_up_out(other, move |_, _, cx| release_out(cx));
    }
    // The tooltip has the button's own hover listener.
    let content = div().id("icon").size_full().flex().items_center().justify_center().child(image).on_hover(move |now, _, cx| {
        hovered.update(cx, |mouse, cx| {
            mouse.hovered = *now;
            cx.notify();
        })
    });
    let element = element.on_click(move |_, window, cx| perform(button, window, cx)).child(content);
    // `setToolTipText`.
    let text = button_text(button, maximized, cx);
    HelpTooltip::by_place(move |_, _| Some(text.clone()))
        .install_on(element, ("window-button-tooltip", button as usize), window, cx)
        .into_any_element()
}

/// The system's font with the icons of title bars: Windows 11's, or 10's.
fn windows_icon_font(cx: &App) -> Option<&'static str> {
    static FONT: std::sync::OnceLock<Option<&'static str>> = std::sync::OnceLock::new();
    *FONT.get_or_init(|| {
        let names = cx.text_system().all_font_names();
        ["Segoe Fluent Icons", "Segoe MDL2 Assets"].into_iter().find(|font| names.iter().any(|name| name == font))
    })
}

/// A button as Windows draws it. The system presses it, so that holding the mouse over the middle one offers its layouts.
fn windows_button(button: WindowButton, height: Pixels, dark: bool, window: &Window, cx: &App) -> AnyElement {
    let shade = |dark_alpha: u32, light_alpha: u32| gpui::rgba(if dark { 0xFFFFFF00 | dark_alpha } else { light_alpha }).into();
    let maximized = window.is_maximized();
    // `ChromeMinimize`, `ChromeMaximize`, `ChromeRestore` and `ChromeClose` in the font.
    let (area, glyph, fallback) = match button {
        WindowButton::Minimize => (WindowControlArea::Min, "\u{E921}", "minimize"),
        WindowButton::Maximize if maximized => (WindowControlArea::Max, "\u{E923}", "restore"),
        WindowButton::Maximize => (WindowControlArea::Max, "\u{E922}", "maximize"),
        WindowButton::Close => (WindowControlArea::Close, "\u{E8BB}", "close"),
    };
    // WinUI's `TextFillColorPrimary` and `TextFillColorDisabled`.
    let text: Hsla = if crate::popup_window::is_active(window, cx) { shade(0xFF, 0xE4) } else { shade(0x5D, 0x5C) };
    // `updateWinControlsTheme`; WinUI's `SubtleFillColorTertiary`; `CloseButtonBackgroundPointerOver` and what goes with it.
    let (hover, pressed, over): (Hsla, Hsla, Option<Hsla>) = match button {
        WindowButton::Close => {
            let red: Hsla = gpui::rgb(0xC42B1C).into();
            (red, red.opacity(0.9), Some(gpui::white()))
        }
        _ => (cx.theme().color_opt("TitlePane.Button.hoverBackground").unwrap_or_else(|| shade(0x0F, 0x09)), shade(0x0A, 0x06), None),
    };
    let hovers = is_mouse_inside(window);
    let group = SharedString::from(format!("window-{}", button.id()));
    let image = match windows_icon_font(cx) {
        Some(font) => div()
            .id("glyph")
            .font(crate::fonts::image_text_font(gpui::font(font)))
            .text_size(px(WINDOWS_GLYPH))
            .line_height(px(WINDOWS_GLYPH))
            .text_color(text)
            .when_some(over.filter(|_| hovers), |image, over| {
                image
                    .group_hover(group.clone(), move |style| style.text_color(over))
                    .group_active(group.clone(), move |style| style.text_color(over.opacity(0.7)))
            })
            .child(glyph)
            .into_any_element(),
        None => icon(format!("expui/windows/{fallback}Small.svg")).stroke(text).into_any_element(),
    };
    div()
        .id(button.id())
        .group(group)
        .window_control_area(area)
        .w(px(WINDOWS_BUTTON))
        .h(height)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .when(hovers, |button| button.hover(move |style| style.bg(hover)))
        .active(move |style| style.bg(pressed))
        .child(image)
        .into_any_element()
}

/// `CustomHeader.createProductIcon`: the app's icon, with the window's menu below it.
struct ProductIcon {
    menu: ContextMenu,
    label: IconLabel,
}

/// The header that the icon is in, which gives its label a border. The label takes the mouse there too.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IconLabel {
    /// `ToolbarFrameHeader`
    Toolbar,
    /// `DefaultFrameHeader`
    Frame,
    /// `DialogHeader`
    Dialog,
}

impl IconLabel {
    fn size(self) -> gpui::Size<Pixels> {
        let (side, above) = match self {
            Self::Toolbar => (ICON_OVERHANG, V),
            Self::Frame => (H, V),
            Self::Dialog => (H, ICON_OVERHANG),
        };
        gpui::size(px(ICON_ROOM + 2. * side), px(ICON_ROOM + 2. * above))
    }
}

fn product_icon(label: IconLabel, window: &mut Window, cx: &mut App) -> Entity<ProductIcon> {
    window.use_keyed_state("window-product-icon", cx, |_, _| ProductIcon { menu: ContextMenu::default(), label })
}

impl ProductIcon {
    /// `FrameHeader.addMenuItems`, or `CustomHeader`'s for a dialog.
    fn entries(&self, window: &Window, cx: &App) -> Vec<MenuEntry> {
        let message = |bundle: &str, key: &str| ActionTexts::message(&format!("messages.{bundle}"), key, &[], cx).unwrap_or_default();
        // Its texts of Close and Restore are in a bundle that Jolt doesn't have, and are those of the buttons.
        let item = |id: &'static str, text: SharedString, enabled: bool| {
            let mut item = MenuItem::new(id, text);
            item.icon = MenuIcon::Path(format!("expui/windows/{id}Small.svg").into());
            item.set_enabled(enabled);
            MenuEntry::Item(item)
        };
        let close = item("close", message("IdeBundle", "window.titleButton.close"), true);
        if self.label == IconLabel::Dialog {
            return vec![close];
        }
        let maximized = window.is_maximized();
        vec![
            item("restore", message("IdeBundle", "window.titleButton.restore"), maximized),
            item("minimize", message("ActionsBundle", "action.MinimizeCurrentWindow.text"), true),
            item("maximize", message("IdeBundle", "action.maximize.text"), !maximized),
            MenuEntry::Separator,
            close,
        ]
    }

    fn show_menu(&mut self, bounds: gpui::Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let entries = self.entries(window, cx);
        // `JBPopupMenu.showBelow`.
        let position = bounds.bottom_left();
        let chosen = |_: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| {
            let button = match id.as_ref() {
                "minimize" => WindowButton::Minimize,
                "close" => WindowButton::Close,
                _ => WindowButton::Maximize,
            };
            // Closing drops this view, which must not be in use then.
            window.defer(cx, move |window, cx| perform(button, window, cx));
        };
        ContextMenu::show(self, |this| &mut this.menu, entries, position, chosen, window, cx);
    }
}

impl Render for ProductIcon {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let images = headers(cx).and_then(|headers| headers.icon.clone());
        let image = images.map(|[small, large]| if window.scale_factor() > 1. { large } else { small });
        let (area, bounds) = crate::action_button::capture_bounds(div());
        // `mousePressed`, with any button.
        let pressed = cx.listener(move |this, _: &MouseDownEvent, window, cx| {
            cx.stop_propagation();
            this.show_menu(bounds.get(), window, cx)
        });
        div()
            .flex_none()
            .child(
                area.on_any_mouse_down(pressed)
                    .w(self.label.size().width)
                    .h(self.label.size().height)
                    .flex()
                    .items_center()
                    .justify_center()
                    .children(image.map(|image| gpui::img(gpui::ImageSource::Render(image)).size(px(PRODUCT_ICON)))),
            )
            .children(self.menu.render(window))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use WindowButton::{Close, Maximize, Minimize};

    #[test]
    fn all_buttons_are_at_one_side() {
        let parse = |setting| Buttons::parse(setting).map(|buttons| (buttons.right, buttons.buttons));
        assert_eq!(parse(":minimize,maximize,close"), Some((true, ALL_BUTTONS.to_vec())));
        // GNOME's own.
        assert_eq!(parse("appmenu:close"), Some((true, vec![Close])));
        assert_eq!(parse("close,minimize:"), Some((false, vec![Close, Minimize])));
        assert_eq!(parse("close:minimize,maximize"), Some((true, vec![Close, Minimize, Maximize])));
        assert_eq!(parse(":"), Some((true, vec![])));
        assert_eq!(parse("close"), None);
        assert_eq!(parse("close:minimize,close"), None);
    }

    #[test]
    fn the_icon_theme_goes_before_the_desktop() {
        assert_eq!(icon_pack(None, DesktopEnv::Gnome), Look::Gnome);
        assert_eq!(icon_pack(None, DesktopEnv::Kde), Look::Kde);
        assert_eq!(icon_pack(Some("Yaru-blue-dark"), DesktopEnv::Kde), Look::Gnome);
        assert_eq!(icon_pack(Some("breeze-dark"), DesktopEnv::Gnome), Look::Kde);
        assert_eq!(icon_pack(Some("Papirus"), DesktopEnv::Kde), Look::Kde);
        assert_eq!(icon_pack(Some("Papirus"), DesktopEnv::Other), Look::Gnome);
    }

    #[test]
    fn desktops_are_known_by_their_names() {
        let named = |name| DesktopEnv::of(Some(name), None, false);
        assert_eq!(named("ubuntu:GNOME"), DesktopEnv::Gnome);
        assert_eq!(named("KDE"), DesktopEnv::Kde);
        assert_eq!(named("Budgie:GNOME"), DesktopEnv::Other);
        assert_eq!(named("labwc:wlroots"), DesktopEnv::Other);
        assert_eq!(DesktopEnv::of(None, Some("gnome-xorg"), true), DesktopEnv::Gnome);
        assert_eq!(DesktopEnv::of(None, None, true), DesktopEnv::Kde);
        // A name that is known goes before the session.
        assert_eq!(DesktopEnv::of(Some("XFCE"), Some("gnome"), true), DesktopEnv::Other);
    }

    #[test]
    fn some_window_managers_keep_their_title_bar() {
        assert!(can_hide_native_title(false, false, Some("ubuntu:GNOME")));
        assert!(!can_hide_native_title(false, false, Some("i3")));
        assert!(!can_hide_native_title(false, false, Some("Hyprland")));
        assert!(!can_hide_native_title(false, true, Some("GNOME")));
        assert!(!can_hide_native_title(false, false, None));
        assert!(can_hide_native_title(true, false, Some("sway")));
    }

    #[test]
    fn a_button_shows_its_state() {
        let mouse = |hovered, pressed| ButtonMouse { hovered, pressed };
        let icon = |maximized, active, mouse| linux_icon(Look::Gnome, Maximize, maximized, active, &mouse);
        assert_eq!(icon(false, true, mouse(false, false)), "linux/theme/gnome/maximize.svg");
        assert_eq!(icon(true, true, mouse(true, false)), "linux/theme/gnome/restoreHover.svg");
        // Pressed also with the pointer moved off it.
        assert_eq!(icon(false, true, mouse(false, true)), "linux/theme/gnome/maximizePressed.svg");
        assert_eq!(icon(false, false, mouse(true, true)), "linux/theme/gnome/maximizeInactive.svg");
        for look in [Look::Gnome, Look::Kde] {
            for button in [Minimize, Maximize, Close] {
                for mouse in [mouse(false, false), mouse(true, false), mouse(false, true)] {
                    for (maximized, active) in [(false, true), (true, true), (true, false)] {
                        let path = linux_icon(look, button, maximized, active, &mouse);
                        assert!(jolt_icons::load(&path, false).is_some(), "{path}");
                    }
                }
            }
        }
    }
}
