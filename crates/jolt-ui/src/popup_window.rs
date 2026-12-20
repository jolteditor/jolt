// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ui/WindowRoundedCornersManager.java
// - platform/platform-impl/src/com/intellij/ui/popup/AbstractPopup.java (show)
// - platform/platform-impl/src/com/intellij/ui/PopupBorder.java

//! A heavyweight popup's window (`AbstractPopup.show` on a `HeavyWeightWindow`): borderless,
//! with the system's shadow, its corners rounded by the runtime
//! (`WindowRoundedCornersManager.setRoundedCorners`) and, in a dark theme on macOS, its border
//! drawn by the runtime on the window too (`[cornerType, borderColor]`), the content's border
//! left empty. Otherwise the content draws the border (`PopupBorder`): a rectangle a pixel wide
//! inside its bounds, which the rounded window clips at the corners.

use gpui::{App, Hsla, Window};

use crate::ActiveTheme;

/// `PopupCornerType`: how the window's corners are rounded.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PopupCornerType {
    /// `IdeaPopupMenuUI.CORNER_RADIUS` (`PopupMenu.borderCornerRadius`).
    RoundedWindow,
    None,
}

/// `WindowRoundedCornersManager.cornerRadius`.
pub fn corner_radius(corner: PopupCornerType, cx: &App) -> f32 {
    match corner {
        PopupCornerType::RoundedWindow => cx.theme().int("PopupMenu.borderCornerRadius", 8) as f32,
        PopupCornerType::None => 0.,
    }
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

/// `JBUI.CurrentTheme.Popup.borderColor(true)`: a popup's border when it shows one with no
/// color of its own.
pub fn default_border(cx: &App) -> Hsla {
    cx.theme().color_or("Popup.borderColor", 0x43454A)
}

/// Makes a newly opened window a heavyweight popup's: borderless with the system's shadow,
/// rounded as `corner` says, and given `border` (the popup's border color when it shows one) as
/// the runtime gives it. Only macOS is styled; Windows 11's rounded corners and border color
/// (DWM) aren't ported.
pub fn configure(window: &Window, corner: PopupCornerType, border: Option<Hsla>, cx: &App) {
    let radius = (corner != PopupCornerType::None).then(|| corner_radius(corner, cx));
    crate::drag_image::make_popup(window, radius, true, false, cx);
    if let Some(color) = border.filter(|_| window_draws_border(cx)) {
        crate::drag_image::border_layer(window, 1., color);
    }
}
