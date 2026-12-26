// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/vcs-impl/src/com/intellij/vcs/commit/CommitInputBorder.kt.

//! The border around a commit message: the New UI's component border, with the focus ring while the message has the focus.

use gpui::{App, Hsla, IntoElement, Styled as _, canvas, px};
use jolt_ui::{ActiveTheme as _, darcula, java2d::fill_even_odd};

/// `COMMIT_BORDER_INSET`.
pub const INSET: f32 = 3.;
/// `DarculaUIUtil.paddings()`, inside the inset.
const PADDING: f32 = 1.;

/// The border along the edges of the element that it is put in, with `background` inside it. The message goes `INSET` in.
pub fn commit_input_border(focused: bool, background: Hsla, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let arc = theme.int("Component.arc", 8) as f32;
    let ring = if focused { theme.color_or("Component.focusColor", 0x3871E1) } else { theme.color_or("Component.borderColor", 0x40434A) };
    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let (x, y) = (f32::from(bounds.origin.x) + PADDING, f32::from(bounds.origin.y) + PADDING);
            let (w, h) = (f32::from(bounds.size.width) - 2. * PADDING, f32::from(bounds.size.height) - 2. * PADDING);
            fill_even_odd(&darcula::inside_component_border(x, y, w, h, arc), background, bounds, window, cx);
            fill_even_odd(&darcula::component_border(x, y, w, h, focused, darcula::BW, arc), ring, bounds, window, cx);
        },
    )
    .absolute()
    .top(px(0.))
    .left(px(0.))
    .size_full()
}
