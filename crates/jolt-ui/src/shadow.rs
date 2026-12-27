// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/ui/ShadowJava2DPainter.kt.

//! The soft shadow around what lies over the frame without a window of its own (`ShadowJava2DPainter`).

use gpui::{Div, Hsla, ParentElement as _, Styled, div, px, rgba};

use crate::java2d::gradient_paint;
use crate::{Insets, Theme};

/// Whose colors and insets it has (`ShadowJava2DPainter.Type`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shadow {
    /// Dialogs in the frame.
    Ide,
    Notification,
}

/// The side that has no shadow, where another balloon is beside it (`hideSide`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HiddenSide {
    /// The corners at the top. The sides start further down, under what covers the top.
    TopCorners,
    Bottom,
}

/// How far down the sides start then.
const COVERED_TOP: f32 = 7.;

impl Shadow {
    fn group(self) -> &'static str {
        match self {
            Self::Ide => "Ide",
            Self::Notification => "Notification",
        }
    }

    /// The room that it takes at each side.
    pub fn insets(self, theme: &Theme) -> Insets {
        theme.defaults().insets(&format!("{}.Shadow.borderInsets", self.group())).unwrap_or(Insets::all(5))
    }

    /// A side's color at its outer (0) or inner (1) end, gray 200 at an alpha of 50 when the theme has none.
    fn color(self, theme: &Theme, side: &str, end: u8) -> Hsla {
        theme.color_opt(&format!("{}.Shadow.{side}{end}Color", self.group())).unwrap_or_else(|| rgba(0xC8C8C832).into())
    }

    /// `paintShadow` in a component `width` by `height`, around what is within its insets, with corners of `arc` and a line of
    /// `border` around it.
    pub fn paint(self, width: f32, height: f32, arc: f32, border: Option<Hsla>, theme: &Theme) -> Vec<Div> {
        self.paint_without(None, width, height, arc, border, theme)
    }

    /// `paintShadow` without the shadow at a side.
    pub fn paint_without(
        self,
        hidden: Option<HiddenSide>,
        width: f32,
        height: f32,
        arc: f32,
        border: Option<Hsla>,
        theme: &Theme,
    ) -> Vec<Div> {
        let (corners, below) = (hidden != Some(HiddenSide::TopCorners), hidden != Some(HiddenSide::Bottom));
        let insets = self.insets(theme);
        let (left, top) = (insets.left as f32, insets.top as f32);
        let (right_width, bottom_height) = (insets.right as f32, insets.bottom as f32);
        let color = |side: &str, end: u8| self.color(theme, side, end);
        let (right, bottom) = (width - right_width, height - bottom_height);
        let (inner_width, inner_height) = (right - left, bottom - top);
        let square = |x: f32, y: f32, side: &str| rect(x, y, arc, arc).bg(color(side, 1));
        // From the middle of its rectangle to the corner of what it is around.
        let corner = |x: f32, y: f32, width: i32, height: i32, side: &str, to: (f32, f32)| {
            let middle = ((width / 2) as f32, (height / 2) as f32);
            gradient_rect((x, y, width as f32, height as f32), middle, color(side, 0), to, color(side, 1))
        };
        let mut parts = Vec::new();
        if arc > 0. {
            parts.extend([square(left, top, "topLeft"), square(right - arc, top, "topRight")]);
            if below {
                parts.extend([square(right - arc, bottom - arc, "bottomRight"), square(left, bottom - arc, "bottomLeft")]);
            }
        }
        parts.push(gradient_rect((left, 0., inner_width, top), (0., 0.), color("top", 0), (0., top), color("top", 1)));
        if below {
            let bounds = (left, bottom, inner_width, bottom_height);
            parts.push(gradient_rect(bounds, (0., 0.), color("bottom", 1), (0., bottom_height), color("bottom", 0)));
        }
        let (side_top, side_height) = if corners { (top, inner_height) } else { (top + COVERED_TOP, inner_height - COVERED_TOP) };
        parts.extend([
            gradient_rect((0., side_top, left, side_height), (0., 0.), color("left", 0), (left, 0.), color("left", 1)),
            gradient_rect((right, side_top, right_width, side_height), (0., 0.), color("right", 1), (right_width, 0.), color("right", 0)),
        ]);
        if corners {
            parts.extend([
                corner(0., 0., insets.left, insets.top, "topLeft", (left, top)),
                corner(right, 0., insets.right, insets.top, "topRight", (0., top)),
            ]);
        }
        if below {
            parts.extend([
                corner(right, bottom, insets.right, insets.bottom, "bottomRight", (0., 0.)),
                corner(0., bottom, insets.left, insets.bottom, "bottomLeft", (left, 0.)),
            ]);
        }
        if let Some(border) = border {
            // `drawRect`, whose lines are a pixel wide around what it is around; one color doesn't show twice at the corners.
            parts.push(
                rect(left - 1., top - 1., inner_width + 2., inner_height + 2.).child(div().size_full().border_1().border_color(border)),
            );
        }
        parts
    }
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Div {
    div().absolute().left(px(x)).top(px(y)).w(px(width)).h(px(height))
}

/// A rectangle filled with `GradientPaint` from `from` (at `p0`) to `to` (at `p1`), both in the rectangle's coordinates.
pub(crate) fn gradient_rect(bounds: (f32, f32, f32, f32), p0: (f32, f32), from: Hsla, p1: (f32, f32), to: Hsla) -> Div {
    let (x, y, width, height) = bounds;
    rect(x, y, width, height).bg(gradient_paint((width, height), p0, from, p1, to))
}
