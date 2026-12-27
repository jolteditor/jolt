// Copyright 2000-2023 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/DarculaUIUtil.java
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/DarculaNewUIUtil.kt
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaTextBorder.java

//! The rings Darcula components paint around themselves, as the even-odd paths Java2D fills:
//! the focus ring and outline (`DarculaUIUtil.doPaint`), the New UI's component border
//! (`DarculaNewUIUtil.paintComponentBorder`) and the search area's
//! (`DarculaTextBorder.paintDarculaSearchArea`). Each path is in logical pixels from the given
//! origin; fill it with `java2d::fill_even_odd`.

use gpui::{App, Bounds, Canvas, Pixels, Styled as _, Window, canvas};

use crate::Theme;
use crate::java2d::{Segment, quad, round_rectangle};

/// `DarculaUIUtil.BW`: the focus ring's width.
pub const BW: f32 = 2.;
/// `DarculaUIUtil.LW`: the outline's width.
pub const LW: f32 = 1.;

/// `DarculaUIUtil.doPaint(g, width, height, arc, bw, symmetric = true)` outside the default
/// macOS theme: the ring between a rectangle with quadratic corners `arc + bw - 2` long (`bw`
/// without an arc) and the one `bw + LW` inside it, whose corners end as far along.
pub fn do_paint(x: f32, y: f32, width: f32, height: f32, arc: f32, bw: f32) -> Vec<Segment> {
    let outer_arc = if arc > 0. { arc + bw - 2. } else { bw };
    let mut path = Vec::new();
    let mut rect = |inset: f32| {
        let (left, top, right, bottom) = (x + inset, y + inset, x + width - inset, y + height - inset);
        let (near_x, near_y, far_x, far_y) = (x + outer_arc, y + outer_arc, x + width - outer_arc, y + height - outer_arc);
        path.push(Segment::Move(far_x, top));
        path.push(quad((far_x, top), (right, top), (right, near_y)));
        path.push(Segment::Line(right, far_y));
        path.push(quad((right, far_y), (right, bottom), (far_x, bottom)));
        path.push(Segment::Line(near_x, bottom));
        path.push(quad((near_x, bottom), (left, bottom), (left, far_y)));
        path.push(Segment::Line(left, near_y));
        path.push(quad((left, near_y), (left, top), (near_x, top)));
        path.push(Segment::Close);
    };
    rect(0.);
    rect(bw + LW);
    path
}

/// `DarculaNewUIUtil.paintComponentRectangle`: [`rounded_ring`], grown by what it is wider than `LW`.
pub fn component_rectangle(x: f32, y: f32, width: f32, height: f32, arc: f32, thick: f32) -> Vec<Segment> {
    let grow = (thick - LW).max(0.);
    rounded_ring(x - grow, y - grow, width + 2. * grow, height + 2. * grow, arc, thick)
}

/// The ring of the focus in the area it fills, which is the edges' of what has it: [`rounded_ring`] of `arc`, `BW` wide, in the focus color.
pub fn focus_ring(arc: f32, theme: &Theme) -> Canvas<()> {
    let color = theme.color_or("Component.focusColor", 0x3871E1);
    let paint = move |bounds: Bounds<Pixels>, _: (), window: &mut Window, cx: &mut App| {
        let area = bounds.map(f32::from);
        let ring = rounded_ring(area.origin.x, area.origin.y, area.size.width, area.size.height, arc, BW);
        crate::java2d::fill_even_odd(&ring, color, bounds, window, cx);
    };
    canvas(|_, _, _| {}, paint).absolute()
}

/// `DarculaNewUIUtil.drawRoundedRectangle`: a ring `thick` wide inside the rectangle, between `RoundRectangle2D`s of `arc` and of
/// `arc - 2 * thick`.
pub fn rounded_ring(x: f32, y: f32, width: f32, height: f32, arc: f32, thick: f32) -> Vec<Segment> {
    let inner_arc = (arc - thick * 2.).max(0.);
    let mut path = round_rectangle(x, y, width, height, arc, arc);
    path.extend(round_rectangle(x + thick, y + thick, width - thick * 2., height - thick * 2., inner_arc, inner_arc));
    path
}

/// `DarculaButtonPainter.paintBorder`'s outline: the ring between the `RoundRectangle2D` of `arc`
/// `bw` in from the bounds and the one `LW` further in, whose arc is `LW` less.
pub fn button_outline(x: f32, y: f32, width: f32, height: f32, arc: f32, bw: f32) -> Vec<Segment> {
    let mut path = round_rectangle(x + bw, y + bw, width - bw * 2., height - bw * 2., arc, arc);
    let inner_arc = if arc > LW { arc - LW } else { 0. };
    let inset = bw + LW;
    path.extend(round_rectangle(x + inset, y + inset, width - inset * 2., height - inset * 2., inner_arc, inner_arc));
    path
}

/// `DarculaNewUIUtil.paintComponentBorder` without an outline, enabled: the focus ring `bw`
/// wide when focused, else the outline `LW` wide. Paint it in `Component.focusColor` or
/// `getOutlineColor`.
pub fn component_border(x: f32, y: f32, width: f32, height: f32, focused: bool, bw: f32, arc: f32) -> Vec<Segment> {
    component_rectangle(x, y, width, height, arc, if focused { bw } else { LW })
}

/// `DarculaNewUIUtil.fillInsideComponentBorder`: the area inside a component border, half a
/// pixel in so it doesn't show past the line at the corners.
pub fn inside_component_border(x: f32, y: f32, width: f32, height: f32, arc: f32) -> Vec<Segment> {
    round_rectangle(x + 0.5, y + 0.5, width - 1., height - 1., arc, arc)
}

/// `DarculaTextBorder.paintDarculaSearchArea`, which paints inside the component less a pixel
/// all round. Its focus ring: with `custom_focus_border`, the component border focused on the
/// rectangle 2 pixels smaller (`paintComponentBorder`); otherwise `paintFocusBorder`
/// (`doPaint` with the arc). Paint it in `Component.focusColor`.
pub fn search_area_focus(x: f32, y: f32, width: f32, height: f32, arc: f32, custom_focus_border: bool) -> Vec<Segment> {
    let (x, y, width, height) = (x + 1., y + 1., width - 2., height - 2.);
    if custom_focus_border {
        // `Rectangle r2 = new Rectangle(r)`, already translated to `r`'s origin.
        component_border(x + 1., y + 1., width - 2., height - 2., true, BW, arc)
    } else {
        do_paint(x, y, width, height, arc, BW)
    }
}

/// `paintDarculaSearchArea`'s background shape, `BW` in: filled in light themes.
pub fn search_area_inside(x: f32, y: f32, width: f32, height: f32, arc: f32) -> Vec<Segment> {
    round_rectangle(x + 1. + BW, y + 1. + BW, width - 2. - BW * 2., height - 2. - BW * 2., arc, arc)
}

/// `paintDarculaSearchArea`'s outline, painted over the focus ring in `getOutlineColor`: between
/// the background shape and the `RoundRectangle2D` `LW` inside it, of `arc - LW`.
pub fn search_area_outline(x: f32, y: f32, width: f32, height: f32, arc: f32) -> Vec<Segment> {
    let (x, y, width, height) = (x + 1., y + 1., width - 2., height - 2.);
    let inner_arc = if arc > LW { arc - LW } else { 0. };
    let mut outline = round_rectangle(x + BW, y + BW, width - BW * 2., height - BW * 2., arc, arc);
    outline.extend(round_rectangle(x + BW + LW, y + BW + LW, width - (BW + LW) * 2., height - (BW + LW) * 2., inner_arc, inner_arc));
    outline
}
