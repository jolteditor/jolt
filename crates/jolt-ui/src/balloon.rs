// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ui/BalloonImpl.java
// - platform/platform-impl/src/com/intellij/ui/popup/BalloonPopupBuilderImpl.java
// - platform/platform-impl/src/com/intellij/openapi/ui/impl/ShadowBorderPainter.java
// - platform/util/ui/src/com/intellij/ui/ScreenUtil.java

//! `BalloonImpl`'s geometry for balloons under, over or left of their target (`Position.below`,
//! `above` and `atLeft`), whose pointer is on the edge towards it: where a balloon goes for its target point, its shape with the
//! pointer, its shadow, and how it paints in the frame (a lightweight balloon of the layered pane).

use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, App, Context, Hsla, InteractiveElement as _, IntoElement, ParentElement, RenderImage, Styled, Task, Window, canvas, div,
    point, px,
};

use crate::java2d::{self, Paint, Segment, Stroke};
use crate::{ActiveTheme, Theme};

/// Where the balloon is from its target (`Balloon.Position`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Position {
    Below,
    Above,
    AtLeft,
    AtRight,
}

impl Position {
    /// `getOtherPositions`.
    fn others(self) -> impl Iterator<Item = Self> {
        [Self::Below, Self::Above, Self::AtRight, Self::AtLeft].into_iter().filter(move |other| *other != self)
    }
}

/// Where along its edge a balloon has its pointer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PointerPlace {
    Middle,
    /// Near the balloon's left end or its top (`myPointerShiftedToStart`).
    Start,
    /// So far from the balloon's left end or its top (`myCornerToPointerDistance`).
    FromCorner(f32),
}

/// A balloon's look (`BalloonPopupBuilderImpl`'s settings as `BalloonImpl` takes them).
#[derive(Clone, Copy, Debug)]
pub struct BalloonStyle {
    pub fill: Hsla,
    pub border: Hsla,
    /// The corners' radius (`getArc`).
    pub arc: f32,
    /// Around the content (`myBorderInsets`): top, left, bottom, right.
    pub insets: (f32, f32, f32, f32),
    /// The pointer's base and length (`getPointerWidth`, `getPointerLength`).
    /// The pointer's width and length where the builder was given them (`myPointerSize`).
    pub pointer: Option<(f32, f32)>,
    /// The room for the shadow around the balloon (`ide.balloon.shadow.size`), 0 without one.
    pub shadow: f32,
    /// How far the balloon keeps from the pane's edges (`myContainerInsets`).
    pub container_insets: f32,
    /// How far past the target the pointer's tip goes (`myCalloutShift`).
    pub callout_shift: f32,
    pub pointer_place: PointerPlace,
    /// How far the target moves for a balloon that goes to the other side of it (`myPositionChangeYShift`).
    pub position_change_shift: f32,
    /// The pointer's color where it isn't the balloon's (`myPointerColor`).
    pub pointer_fill: Option<Hsla>,
    /// Whether it keeps the mouse from what is under it (`myBlockClicks`).
    pub blocks_clicks: bool,
}

/// `BalloonImpl`'s pointer at a top or bottom edge, and at a side: its width and its length.
const TOPBOTTOM_POINTER: (f32, f32) = (14., 10.);
const SIDE_POINTER: (f32, f32) = (11., 8.);
/// The border insets a builder given none uses (`JBInsets.create(5, 8)`).
pub const DEFAULT_INSETS: (f32, f32, f32, f32) = (5., 8., 5., 8.);
/// `ide.balloon.shadow.size`.
pub const SHADOW_SIZE: f32 = 24.;
/// `BalloonPopupBuilderImpl.myContentInsets`.
pub const CONTAINER_INSETS: f32 = 2.;

/// `IdeTooltipManager.getTextBackground`: the editor scheme's color for tooltips, if it has one, or the theme's.
pub fn tooltip_background(theme: &Theme) -> Hsla {
    theme.editor_scheme().color("TOOLTIP").map_or_else(|| theme.color_or("ToolTip.background", 0x3C3F41), crate::hsla)
}

impl BalloonStyle {
    /// `IdeTooltipManager.doShow`'s balloon: the tooltip's colors (`getTextBackground`,
    /// `JBUI.CurrentTheme.Tooltip.borderColor`), the builder's default insets and pointer,
    /// `RoundedTooltip`'s corners (`ToolTip.borderCornerRadius`), a shadow, and
    /// `IdeTooltip`'s callout shift of 4.
    pub fn tooltip(theme: &Theme) -> Self {
        Self {
            fill: tooltip_background(theme),
            border: theme.color_or("ToolTip.borderColor", 0x636569),
            arc: theme.int("ToolTip.borderCornerRadius", 4) as f32,
            insets: DEFAULT_INSETS,
            pointer: None,
            shadow: SHADOW_SIZE,
            container_insets: CONTAINER_INSETS,
            callout_shift: 4.,
            pointer_place: PointerPlace::Middle,
            position_change_shift: 0.,
            pointer_fill: None,
            blocks_clicks: false,
        }
    }

    fn pointer_size(&self, position: Position) -> (f32, f32) {
        self.pointer.unwrap_or(match position {
            Position::Below | Position::Above => TOPBOTTOM_POINTER,
            Position::AtLeft | Position::AtRight => SIDE_POINTER,
        })
    }

    /// `getPointerLength`.
    pub fn pointer_length(&self, position: Position) -> f32 {
        self.pointer_size(position).1
    }

    /// The half of `getPointerWidth`, in Java's integers.
    fn half_pointer_width(&self, position: Position) -> f32 {
        (self.pointer_size(position).0 as i32 / 2) as f32
    }

    /// The size of a balloon without a pointer around content of `content` size (`getPointlessBorder`), without the shadow.
    fn body(&self, content: (f32, f32)) -> (f32, f32) {
        let (top, left, bottom, right) = self.insets;
        (content.0 + left + right, content.1 + top + bottom)
    }

    /// The balloon's size around content of `content` size (`getContentSizeFor`: the pointless
    /// border's insets with the pointer's length on the target's side), without the shadow.
    pub fn size(&self, content: (f32, f32), position: Position) -> (f32, f32) {
        let (width, height) = self.body(content);
        match position {
            Position::AtLeft | Position::AtRight => (width + self.pointer_length(position), height),
            Position::Below | Position::Above => (width, height + self.pointer_length(position)),
        }
    }
}

/// Where a balloon shows: its shape's bounds in the pane (without the shadow), its position,
/// the pointer's tip and whether it has a pointer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub position: Position,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub target: (f32, f32),
    pub pointer: bool,
}

impl Placement {
    /// The content's origin in the pane (`createBorder`: the insets, the pointer's length on
    /// the target's side).
    pub fn content_origin(&self, style: &BalloonStyle) -> (f32, f32) {
        let pointer = |position| if self.pointer && self.position == position { style.pointer_length(position) } else { 0. };
        (self.x + style.insets.1 + pointer(Position::AtRight), self.y + style.insets.0 + pointer(Position::Below))
    }

    /// Whether a point is on the balloon or its pointer, not on the shadow (`MyComponent.contains`).
    pub fn contains(&self, style: &BalloonStyle, (x, y): (f32, f32)) -> bool {
        let length = if self.pointer { style.pointer_length(self.position) } else { 0. };
        // How far the point is into the balloon from the side its pointer is on, and beside the pointer's tip.
        let (depth, beside) = match self.position {
            Position::Below => (y - self.y, x - self.target.0),
            Position::Above => (self.y + self.height - y, x - self.target.0),
            Position::AtLeft => (self.x + self.width - x, y - self.target.1),
            Position::AtRight => (x - self.x, y - self.target.1),
        };
        let in_bounds = (self.x..self.x + self.width).contains(&x) && (self.y..self.y + self.height).contains(&y);
        let half = style.half_pointer_width(self.position);
        in_bounds && (depth >= length || beside.abs() <= half * depth / length)
    }

    /// The shadowed component's bounds (`MyComponent`), which `isInside` and the movement
    /// toward the balloon look at.
    pub fn component_bounds(&self, style: &BalloonStyle) -> (f32, f32, f32, f32) {
        (self.x - style.shadow, self.y - style.shadow, self.width + 2. * style.shadow, self.height + 2. * style.shadow)
    }
}

/// `getShiftedPoint`.
fn shifted(position: Position, (x, y): (f32, f32), shift: f32) -> (f32, f32) {
    match position {
        Position::Below => (x, y + shift),
        Position::Above => (x, y - shift),
        Position::AtLeft => (x - shift, y),
        Position::AtRight => (x + shift, y),
    }
}

/// `ScreenUtil.moveToFit` with `crop`: the rectangle moved (and cut) to stay in the container
/// inside `padding`.
fn move_to_fit(rect: &mut (f32, f32, f32, f32), container: (f32, f32), padding: f32) {
    let (mut x, mut y, mut w, mut h) = (rect.0 - padding, rect.1 - padding, rect.2 + 2. * padding, rect.3 + 2. * padding);
    if x + w > container.0 {
        x = container.0 - w;
    }
    if x < 0. {
        x = 0.;
    }
    if x + w > container.0 {
        w = container.0 - x;
    }
    if y + h > container.1 {
        y = container.1 - h;
    }
    if y < 0. {
        y = 0.;
    }
    if y + h > container.1 {
        h = container.1 - y;
    }
    *rect = (x + padding, y + padding, w - 2. * padding, h - 2. * padding);
}

/// `getUpdatedBounds`: how far from the balloon's left the target is for `myPointerShiftedToStart`.
const START_OFFSET: i32 = 20;

/// `getUpdatedBounds`: a balloon with a pointer centered on the target past it
/// (`getLocation`), one without centered on the target, then moved with its shadow to fit the
/// pane; the bounds without the shadow.
fn updated_bounds(
    style: &BalloonStyle,
    position: Position,
    target: (f32, f32),
    size: (f32, f32),
    pointer: bool,
    pane: (f32, f32),
) -> (f32, f32, f32, f32) {
    let (w, h) = size;
    // `StartupUiUtil.getCenterPoint` of an empty rectangle: Java's division of the negative width.
    let center_x = target.0 + ((-(w as i32)) / 2) as f32;
    // Where an edge starts that is `length` long, for a target `at` along it.
    let along = |at: f32, length: f32, center: f32| match style.pointer_place {
        PointerPlace::Start if (length as i32) / 2 > START_OFFSET => at - START_OFFSET as f32,
        PointerPlace::Middle | PointerPlace::Start => center,
        // `getDistance`: no nearer to either corner than there is room for the pointer.
        PointerPlace::FromCorner(distance) => {
            let indent = style.arc + style.half_pointer_width(position);
            at - if distance < indent { indent } else { distance.min(length - indent) }
        }
    };
    let (x, y) = if pointer {
        match position {
            Position::Below => (along(target.0, w, center_x), target.1),
            Position::Above => (along(target.0, w, center_x), target.1 - h),
            Position::AtLeft | Position::AtRight => {
                let center_y = target.1 + ((-(h as i32)) / 2) as f32;
                let x = if position == Position::AtLeft { target.0 - w } else { target.0 };
                (x, along(target.1, h, center_y))
            }
        }
    } else {
        (target.0 - ((w as i32) / 2) as f32, target.1 - ((h as i32) / 2) as f32)
    };
    let s = style.shadow;
    let mut rect = (x - s, y - s, w + 2. * s, h + 2. * s);
    move_to_fit(&mut rect, pane, style.container_insets);
    (rect.0 + s, rect.1 + s, rect.2 - 2. * s, rect.3 - 2. * s)
}

/// `AbstractPosition.isOkToHavePointer`: the target outside the balloon, as far from its
/// pointless part as a pointer reaches, and the pointer between the corners.
fn ok_to_have_pointer(style: &BalloonStyle, position: Position, target: (f32, f32), bounds: (f32, f32, f32, f32)) -> bool {
    let (x, y, w, h) = bounds;
    if x < target.0 && x + w > target.0 && y < target.1 && y + h > target.1 {
        return false;
    }
    let length = style.pointer_length(position);
    let distance = match position {
        Position::Below => (y + length) - target.1,
        Position::Above => target.1 - (y + h - length),
        Position::AtLeft => target.0 - (x + w - length),
        Position::AtRight => (x + length) - target.0,
    };
    if distance < length - 1. || distance > 2. * length {
        return false;
    }
    let half = style.half_pointer_width(position);
    let beside = matches!(position, Position::AtLeft | Position::AtRight);
    let (start, length, at) = if beside { (y, h, target.1) } else { (x, w, target.0) };
    let (from, to) = (start + style.arc - 1., start + length - style.arc + 1.);
    from <= at - half && at + half <= to
}

/// Where a window's balloons can be (`JRootPane.getLayeredPane`).
#[derive(Clone, Copy, Debug)]
pub struct Pane {
    /// Where it starts in the window.
    pub top: f32,
    pub width: f32,
    pub height: f32,
}

impl Pane {
    /// The window's: a dialog's is below its title bar.
    pub fn of(window: &Window, cx: &App) -> Self {
        let size = window.viewport_size().map(f32::from);
        let top = crate::dialog::content_top(window, cx);
        Self { top, width: size.width, height: size.height - top }
    }
}

impl From<(f32, f32)> for Pane {
    fn from((width, height): (f32, f32)) -> Self {
        Self { top: 0., width, height }
    }
}

/// `BalloonImpl.show`'s placement for a balloon of content `content` size pointing at `point`
/// from `preferred`: the target shifted by the callout; a balloon whose pointer can't reach it
/// and that doesn't fit the pane moves to the other position that shows most of it, and one
/// whose pointer still can't reach it shows without a pointer.
pub fn place(style: &BalloonStyle, content: (f32, f32), point: (f32, f32), preferred: Position, pane: impl Into<Pane>) -> Placement {
    let Pane { top, width, height } = pane.into();
    let placement = place_in(style, content, (point.0, point.1 - top), preferred, (width, height));
    Placement { y: placement.y + top, target: (placement.target.0, placement.target.1 + top), ..placement }
}

fn place_in(style: &BalloonStyle, content: (f32, f32), point: (f32, f32), preferred: Position, pane: (f32, f32)) -> Placement {
    let mut position = preferred;
    let mut size = style.size(content, position);
    let mut target = shifted(position, point, style.callout_shift);
    let adjusted = updated_bounds(style, position, target, size, true, pane);
    if !ok_to_have_pointer(style, position, target, adjusted) {
        // `getRecForPosition(position, false)`: the balloon where it would be, with its shadow.
        let relative = |position: Position, target: (f32, f32)| {
            let size = style.size(content, position);
            let center_x = target.0 - ((size.0 as i32) / 2) as f32;
            let (x, y) = match position {
                Position::Below => (center_x, target.1),
                Position::Above => (center_x, target.1 - size.1),
                Position::AtLeft => (target.0 - size.0, target.1 - ((size.1 as i32) / 2) as f32),
                Position::AtRight => (target.0, target.1 - ((size.1 as i32) / 2) as f32),
            };
            (x - style.shadow, y - style.shadow, size.0 + 2. * style.shadow, size.1 + 2. * style.shadow)
        };
        let inset = style.container_insets;
        let pane_rect = (inset, inset, pane.0 - inset, pane.1 - inset);
        let area = |r: (f32, f32, f32, f32)| {
            let w = (r.0 + r.2).min(pane_rect.0 + pane_rect.2) - r.0.max(pane_rect.0);
            let h = (r.1 + r.3).min(pane_rect.1 + pane_rect.3) - r.1.max(pane_rect.1);
            w.max(0.) * h.max(0.)
        };
        let rect = relative(position, target);
        let fits = rect.0 >= pane_rect.0
            && rect.1 >= pane_rect.1
            && rect.0 + rect.2 <= pane_rect.0 + pane_rect.2
            && rect.1 + rect.3 <= pane_rect.1 + pane_rect.3;
        if !fits {
            let mut most = area(rect);
            for other in preferred.others() {
                if area(relative(other, target)) > most {
                    most = area(relative(other, target));
                    position = other;
                }
            }
            if position != preferred {
                // `getChangeShift`.
                let change = match (preferred, position) {
                    (Position::Above, Position::Below) => style.position_change_shift,
                    (Position::Below, Position::Above) => -style.position_change_shift,
                    _ => 0.,
                };
                target = shifted(position, point, style.callout_shift.max(0.) + change);
                size = style.size(content, position);
            }
        }
    }
    let bounds = updated_bounds(style, position, target, size, true, pane);
    let pointer = ok_to_have_pointer(style, position, target, bounds);
    // `createComponent` again with `getPointlessBorder`.
    let (x, y, width, height) = if pointer { bounds } else { updated_bounds(style, position, target, style.body(content), false, pane) };
    Placement { position, x, y, width, height, target, pointer }
}

/// Where a balloon without a pointer shows: around `point` (`setShowCallout(false)`).
pub fn place_without_pointer(style: &BalloonStyle, content: (f32, f32), point: (f32, f32), pane: (f32, f32)) -> Placement {
    let (x, y, width, height) = updated_bounds(style, Position::Below, point, style.body(content), false, pane);
    Placement { position: Position::Below, x, y, width, height, target: point, pointer: false }
}

/// The balloon's outline (`getPointingShape` with `Shaper`, or `getPointlessShape`'s
/// `RoundRectangle2D`), in the pane.
pub fn shape(style: &BalloonStyle, placement: &Placement) -> Vec<Segment> {
    let Placement { position, x, y, width, height, target, pointer } = *placement;
    let arc = style.arc;
    if !pointer {
        return java2d::round_rectangle(x, y, width - 1., height - 1., 2. * arc, 2. * arc);
    }
    let (max_x, max_y) = ((x + width).trunc(), (y + height).trunc());
    let half = style.half_pointer_width(position);
    let length = style.pointer_length(position);
    let quad = |from: (f32, f32), control: (f32, f32), to: (f32, f32)| java2d::quad(from, control, to);
    let mut path: Vec<Segment> = Vec::new();
    let mut current;
    match position {
        Position::Below => {
            // From the tip: down the pointer's right side, round the right, bottom and left
            // sides, and back up its left side.
            let tip = (target.0, target.1.min(y));
            path.push(Segment::Move(tip.0, tip.1));
            current = (tip.0 + half, tip.1 + length);
            path.push(Segment::Line(current.0, current.1));
            let right = max_x - arc - 1.;
            current = (right, current.1);
            path.push(Segment::Line(current.0, current.1));
            let next = (current.0 + arc, current.1 + arc);
            path.push(quad(current, (current.0 + arc, current.1), next));
            current = next;
            current = (current.0, max_y - arc - 1.);
            path.push(Segment::Line(current.0, current.1));
            let next = (current.0 - arc, current.1 + arc);
            path.push(quad(current, (current.0, current.1 + arc), next));
            current = next;
            current = (x + arc, current.1);
            path.push(Segment::Line(current.0, current.1));
            let next = (current.0 - arc, current.1 - arc);
            path.push(quad(current, (current.0 - arc, current.1), next));
            current = next;
            current = (current.0, y + arc + length);
            path.push(Segment::Line(current.0, current.1));
            let next = (current.0 + arc, current.1 - arc);
            path.push(quad(current, (current.0, current.1 - arc), next));
            current = next;
            path.push(Segment::Line(tip.0 - half, current.1));
            path.push(Segment::Line(tip.0, tip.1));
            path.push(Segment::Close);
        }
        Position::Above => {
            let tip = (target.0, target.1.max(max_y));
            path.push(Segment::Move(tip.0, tip.1));
            current = (tip.0 - half, tip.1 - length + 1.);
            path.push(Segment::Line(current.0, current.1));
            current = (x + arc, current.1);
            path.push(Segment::Line(current.0, current.1));
            let next = (current.0 - arc, current.1 - arc);
            path.push(quad(current, (current.0 - arc, current.1), next));
            current = next;
            current = (current.0, y + arc);
            path.push(Segment::Line(current.0, current.1));
            let next = (current.0 + arc, current.1 - arc);
            path.push(quad(current, (current.0, current.1 - arc), next));
            current = next;
            current = (max_x - arc - 1., current.1);
            path.push(Segment::Line(current.0, current.1));
            let next = (current.0 + arc, current.1 + arc);
            path.push(quad(current, (current.0 + arc, current.1), next));
            current = next;
            current = (current.0, max_y - arc - length - 1.);
            path.push(Segment::Line(current.0, current.1));
            current = (current.0, current.1 + 2.);
            path.push(Segment::Line(current.0, current.1));
            let next = (current.0 - arc, current.1 + arc);
            path.push(quad(current, (current.0, current.1 + arc), next));
            current = next;
            path.push(Segment::Line(tip.0 + half, current.1));
            path.push(Segment::Line(tip.0, tip.1));
            path.push(Segment::Close);
        }
        Position::AtLeft => {
            // From the tip: down the right side, round the bottom, left and top sides, and back
            // down the right side to the pointer.
            let tip = (target.0.max(max_x), target.1);
            let right = max_x - length - 1.;
            let (left, top, bottom) = (x, y, max_y - 1.);
            path.push(Segment::Move(tip.0, tip.1));
            path.push(Segment::Line(right, tip.1 + half));
            path.push(Segment::Line(right, bottom - arc));
            path.push(quad((right, bottom - arc), (right, bottom), (right - arc, bottom)));
            path.push(Segment::Line(left + arc, bottom));
            path.push(quad((left + arc, bottom), (left, bottom), (left, bottom - arc)));
            path.push(Segment::Line(left, top + arc));
            path.push(quad((left, top + arc), (left, top), (left + arc, top)));
            path.push(Segment::Line(right - arc, top));
            path.push(quad((right - arc, top), (right, top), (right, top + arc)));
            path.push(Segment::Line(right, tip.1 - half));
            path.push(Segment::Line(tip.0, tip.1));
            path.push(Segment::Close);
        }
        Position::AtRight => {
            // From the tip: up the left side, round the top, right and bottom sides, and back up the left side to the
            // pointer.
            let tip = (target.0.min(x), target.1);
            let left = tip.0 + length;
            let (right, top, bottom) = (max_x - 1., y, max_y - 1.);
            path.push(Segment::Move(tip.0, tip.1));
            path.push(Segment::Line(left, tip.1 - half));
            path.push(Segment::Line(left, top + arc));
            path.push(quad((left, top + arc), (left, top), (left + arc, top)));
            path.push(Segment::Line(right - arc, top));
            path.push(quad((right - arc, top), (right, top), (right, top + arc)));
            path.push(Segment::Line(right, bottom - arc));
            path.push(quad((right, bottom - arc), (right, bottom), (right - arc, bottom)));
            path.push(Segment::Line(left + arc, bottom));
            path.push(quad((left + arc, bottom), (left, bottom), (left, bottom - arc)));
            path.push(Segment::Line(left, tip.1 + half));
            path.push(Segment::Line(tip.0, tip.1));
            path.push(Segment::Close);
        }
    }
    path
}

/// `ShadowBorderPainter.createShadow(image, 0, 0, false, size)` from the alpha of the painted
/// balloon, all in device pixels: the image scaled `size` wider (and as much taller in proportion)
/// by repeating pixels (`SCALE_FAST`), its alpha box-averaged over `2 * size` pixels along the
/// rows then the columns at a fifth of it, in black; with where it goes from the image's origin.
pub fn shadow_image(source: &RenderImage, size: i32) -> Option<(Arc<RenderImage>, i32, i32)> {
    let dimensions = source.size(0);
    let (width, height) = (i32::from(dimensions.width) as usize, i32::from(dimensions.height) as usize);
    let bytes = source.as_bytes(0)?;
    let ratio = width as f32 / height as f32;
    let scaled_width = (width as f32 + size as f32) as usize;
    let scaled_height = (height as f32 + size as f32 / ratio) as usize;
    // `ReplicateScaleFilter`: each pixel from the source pixel its center falls in.
    let columns: Vec<usize> = (0..scaled_width).map(|x| (2 * x * width + width) / (2 * scaled_width)).collect();
    let rows: Vec<usize> = (0..scaled_height).map(|y| (2 * y * height + height) / (2 * scaled_height)).collect();
    let size = size as usize;
    let window = 2 * size;
    let (out_width, out_height) = (scaled_width + window, scaled_height + window);
    let mut alpha = vec![0i32; out_width * out_height];
    for (y, &row) in rows.iter().enumerate() {
        for (x, &column) in columns.iter().enumerate() {
            alpha[(y + size) * out_width + x + size] = bytes[(row * width + column) * 4 + 3] as i32;
        }
    }
    // `boxAverage`: the sum over [i - size, i + size), values outside the line counting as none.
    let box_average = |values: &[i32], start: usize, step: usize, length: usize, scale: f32, to: &mut [i32]| {
        let mut prefix = vec![0i32; length + 1];
        for i in 0..length {
            prefix[i + 1] = prefix[i] + values[start + i * step];
        }
        for i in 0..length {
            let low = i.saturating_sub(size);
            let high = (i + size).min(length);
            to[start + i * step] = ((prefix[high] - prefix[low]) as f32 * scale / window as f32) as i32;
        }
    };
    let mut blurred_rows = vec![0i32; alpha.len()];
    for y in 0..out_height {
        box_average(&alpha, y * out_width, 1, out_width, 1., &mut blurred_rows);
    }
    let mut result = vec![0i32; alpha.len()];
    for x in 0..out_width {
        box_average(&blurred_rows, x, out_width, out_height, 0.2, &mut result);
    }
    let mut pixels = vec![0u8; out_width * out_height * 4];
    for (i, value) in result.iter().enumerate() {
        pixels[i * 4 + 3] = (*value).clamp(0, 255) as u8;
    }
    let buffer = image::RgbaImage::from_raw(out_width as u32, out_height as u32, pixels)?;
    // `new Shadow(shadow, x - size - 5, y - size + 2)`.
    Some((Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])), -(size as i32) - 5, -(size as i32) + 2))
}

/// The shadows made, by the picture of what casts them, which `java2d` keeps too.
#[derive(Default)]
struct ShadowCache(std::collections::HashMap<gpui::ImageId, Option<Shadow>>);

impl gpui::Global for ShadowCache {}

/// The most shadows kept; the cache starts over past it.
const SHADOW_LIMIT: usize = 64;

/// A shadow and where it goes ([`shadow_image`]).
type Shadow = (Arc<RenderImage>, i32, i32);

/// [`shadow_image`], made once: a balloon is drawn again with all else in the window.
fn shadow_of(source: &RenderImage, size: i32, cx: &mut App) -> Option<Shadow> {
    if let Some(shadow) = cx.default_global::<ShadowCache>().0.get(&source.id) {
        return shadow.clone();
    }
    let shadow = shadow_image(source, size);
    let cache = &mut cx.default_global::<ShadowCache>().0;
    if cache.len() >= SHADOW_LIMIT {
        cache.clear();
    }
    cache.insert(source.id, shadow.clone());
    shadow
}

/// The frames a balloon fades in or out in.
const FADE_FRAMES: u32 = 8;

/// `BalloonImpl.runAnimation`: tells `step` how far a balloon has faded in or out, up to 1 after `cycle`, until it returns
/// false. The task's result is whether it came to the end.
pub fn fade<V: 'static>(
    cycle: Duration,
    cx: &mut Context<V>,
    mut step: impl FnMut(&mut V, f32, &mut Context<V>) -> bool + 'static,
) -> Task<bool> {
    cx.spawn(async move |view, cx| {
        for frame in 1..=FADE_FRAMES {
            cx.background_executor().timer(cycle / FADE_FRAMES).await;
            let progress = frame as f32 / FADE_FRAMES as f32;
            if !view.update(cx, |view, cx| step(view, progress, cx)).unwrap_or(false) {
                return false;
            }
        }
        true
    })
}

/// `BalloonImpl.myHideOnCloseClick`: a middle or Shift-click in the balloon, at `bounds` in the window, closes it before anything in it
/// hears of the press.
pub(crate) fn close_click(bounds: (f32, f32, f32, f32), close: impl Fn(&mut Window, &mut App) + 'static) -> impl IntoElement {
    let listen = move |_: gpui::Bounds<gpui::Pixels>, _: (), window: &mut Window, _: &mut App| {
        window.on_mouse_event(move |event: &gpui::MouseDownEvent, phase, window, cx| {
            let at = (f32::from(event.position.x), f32::from(event.position.y));
            if phase.capture() && crate::press::is_close_press(event) && crate::ide_tooltip::contains(bounds, at) {
                cx.stop_propagation();
                window.prevent_default();
                close(window, cx);
            }
        });
    };
    gpui::canvas(|_, _, _| (), listen).absolute().size_0()
}

/// The balloon in the frame (`MyComponent` in the layered pane): its shadow, its shape filled
/// and outlined (a 1 pixel `BasicStroke`, antialiased) and `content` at its origin, at `opacity`
/// while it fades (`myAlpha`).
pub fn render(
    style: &BalloonStyle,
    placement: &Placement,
    opacity: f32,
    content: AnyElement,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let (cx0, cy0, cw, ch) = placement.component_bounds(style);
    let local = Placement { x: style.shadow, y: style.shadow, target: (placement.target.0 - cx0, placement.target.1 - cy0), ..*placement };
    let segments = shape(style, &local);
    let paint =
        Paint { fill: Some(style.fill), stroke: Some(Stroke::new(style.border, 1.)), normalize: crate::java2d::StrokeControl::Normalize };
    let scale = window.scale_factor();
    let shadow = (style.shadow > 0. && !crate::UiSettings::get(cx).simplified)
        .then(|| {
            java2d::render_path(&segments, paint, cw, ch, scale, cx).and_then(|image| shadow_of(&image, (style.shadow / 2.) as i32, cx))
        })
        .flatten();
    let (content_x, content_y) = placement.content_origin(style);
    let style = *style;
    let shape_layer = canvas(
        move |_, _, _| {},
        move |bounds, _, window, cx| {
            if let Some((shadow, dx, dy)) = &shadow {
                // In device pixels from the component's origin, drawn unscaled.
                let size = shadow.size(0);
                let shadow_bounds = gpui::Bounds::new(
                    point(bounds.origin.x + px(*dx as f32 / scale), bounds.origin.y + px(*dy as f32 / scale)),
                    gpui::size(px(i32::from(size.width) as f32 / scale), px(i32::from(size.height) as f32 / scale)),
                );
                window.paint_image(shadow_bounds, shadow_bounds, Default::default(), shadow.clone(), 0, false).ok();
            }
            let origin = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
            let moved = Placement {
                x: local.x + origin.0,
                y: local.y + origin.1,
                target: (local.target.0 + origin.0, local.target.1 + origin.1),
                ..local
            };
            let outline = shape(&style, &moved);
            let Some(pointer) = style.pointer_fill.filter(|_| moved.pointer) else {
                java2d::paint_path(&outline, paint, bounds, window, cx);
                return;
            };
            // The shape without its pointless part, which starts a pixel past the pointer.
            java2d::paint_path(&outline, Paint { stroke: None, ..paint }, bounds, window, cx);
            let reach = style.pointer_length(moved.position) + 1.;
            let (x, y, w, h) = (moved.x, moved.y, moved.width, moved.height);
            let part = match moved.position {
                Position::Below => (x, y, w, reach),
                Position::Above => (x, y + h - reach, w, reach),
                Position::AtLeft => (x + w - reach, y, reach, h),
                Position::AtRight => (x, y, reach, h),
            };
            let part = gpui::Bounds::new(point(px(part.0), px(part.1)), gpui::size(px(part.2), px(part.3)));
            let filled = Paint { fill: Some(pointer), stroke: None, ..paint };
            window.with_content_mask(Some(gpui::ContentMask { bounds: part }), |window| {
                java2d::paint_path(&outline, filled, bounds, window, cx);
            });
            java2d::paint_path(&outline, Paint { fill: None, ..paint }, bounds, window, cx);
        },
    )
    .absolute()
    .size_full();
    // The balloon without its pointer (`getPointlessContentRec`).
    let (mut body_width, mut body_height) = (px(local.width), px(local.height));
    let (mut body_x, mut body_y) = (px(local.x), px(local.y));
    let length = px(if local.pointer { style.pointer_length(local.position) } else { 0. });
    match local.position {
        Position::Below => (body_y, body_height) = (body_y + length, body_height - length),
        Position::Above => body_height -= length,
        Position::AtLeft => body_width -= length,
        Position::AtRight => (body_x, body_width) = (body_x + length, body_width - length),
    }
    let blocker = style.blocks_clicks.then(|| div().absolute().left(body_x).top(body_y).w(body_width).h(body_height).occlude());
    let theme = cx.theme();
    gpui::deferred(
        gpui::anchored().position(point(px(cx0), px(cy0))).child(
            // No listeners of its own: the mouse goes through to what is under it, but not its cursor.
            div()
                .relative()
                .w(px(cw))
                .h(px(ch))
                .opacity(opacity)
                .font(crate::fonts::ui_font(&theme.ui_font_family))
                .text_size(theme.ui_font_size)
                .child(shape_layer)
                .child(div().absolute().left(px(local.x)).top(px(local.y)).w(px(local.width)).h(px(local.height)).cursor_default())
                .children(blocker)
                .child(div().absolute().left(px(content_x - cx0)).top(px(content_y - cy0)).child(content)),
        ),
    )
    .with_priority(1)
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn style() -> BalloonStyle {
        BalloonStyle {
            fill: gpui::black(),
            border: gpui::black(),
            arc: 8.,
            insets: (12., 12., 14., 12.),
            pointer: Some((16., 8.)),
            shadow: 0.,
            container_insets: 2.,
            callout_shift: 0.,
            pointer_place: PointerPlace::Start,
            position_change_shift: 0.,
            pointer_fill: None,
            blocks_clicks: false,
        }
    }

    #[test]
    fn a_dialogs_balloon_stays_below_the_title_bar() {
        let style = style();
        let placed = |top: f32| place(&style, (100., 20.), (60., 100.), Position::AtRight, Pane { top, width: 400., height: 400. - top });
        let (whole, dialog) = (placed(0.), placed(80.));
        assert_eq!(dialog.y, 80. + style.container_insets);
        assert!(dialog.y > whole.y);
        assert_eq!(dialog.target, whole.target);
    }

    /// The preview of the lines at a place in a scroll bar, as IntelliJ shows it.
    #[test]
    fn a_balloon_left_of_its_target_starts_over_it() {
        let style = style();
        let placed = place(&style, (869., 220.), (1342., 701.), Position::AtLeft, (1400., 1000.));
        assert!(placed.position == Position::AtLeft && placed.pointer);
        assert_eq!((placed.x, placed.y, placed.width, placed.height), (441., 681., 901., 246.));
        // The body, the pointer's tip and what is beside it.
        let on = [(500., 700.), (1333., 690.), (1340., 701.), (1340., 710.), (1342.5, 701.)];
        assert_eq!(on.map(|at| placed.contains(&style, at)), [true, true, true, false, false]);
    }
}
