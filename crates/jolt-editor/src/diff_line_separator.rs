// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/diff-impl/src/com/intellij/diff/util/DiffLineSeparatorRenderer.java.

//! The wavy line that a comparison shows in place of lines without changes: across an editor, and over the divider from one
//! side to the other.

use std::cell::RefCell;
use std::sync::Arc;

use gpui::{App, Bounds, Hsla, Pixels, RenderImage, Window, point, px, size};
use jolt_ui::java2d::{self, Paint, Segment, Stroke, StrokeControl, quad};

/// `diff.divider.width`.
pub const DIVIDER_WIDTH: f32 = 24.;
/// `getStepSize`: a quarter of a wave.
const STEP: f32 = DIVIDER_WIDTH / 6.;
const PERIOD: f32 = STEP * 4.;
/// `getHeight`: half of a wave's.
const HEIGHT: f32 = 3.;
/// `getAAGap`.
const GAP: f32 = 1.;
const IMAGE_HEIGHT: f32 = 2. * HEIGHT + 2. * GAP;

/// `getWaveColor`.
pub fn wave_color(scheme: &jolt_theme::EditorColorsScheme) -> Hsla {
    let color = ["DIFF_SEPARATOR_WAVE", "DIFF_SEPARATORS_BACKGROUND"].into_iter().find_map(|key| scheme.color(key));
    color.map_or_else(|| gpui::rgb(0x808080).into(), jolt_ui::hsla)
}

fn stroke(color: Hsla, is_hovered: bool) -> Paint {
    let width = if is_hovered { 2. } else { 1. };
    Paint { fill: None, stroke: Some(Stroke::new(color, width)), normalize: StrokeControl::Normalize }
}

/// `getVerticalOffset`: how far below its line's top the wave is.
fn vertical_offset(line_height: f32) -> f32 {
    ((line_height - 2. * HEIGHT - 2. * GAP) / 2.).trunc()
}

/// `createImage`: one wave, from crest to crest.
fn wave_image(color: Hsla, is_hovered: bool, scale: f32, cx: &mut App) -> Option<Arc<RenderImage>> {
    type Key = (Hsla, bool, f32);
    thread_local! {
        static CACHED: RefCell<Vec<(Key, Arc<RenderImage>)>> = const { RefCell::new(Vec::new()) };
    }
    let key = (color, is_hovered, scale);
    if let Some(image) = CACHED.with_borrow(|cached| cached.iter().find(|(own, _)| *own == key).map(|(_, image)| image.clone())) {
        return Some(image);
    }
    let (upper, center, lower) = (GAP, HEIGHT + GAP, 2. * HEIGHT + GAP);
    let half = STEP / 2.;
    let places = [(0., upper), (STEP, center), (2. * STEP, lower), (3. * STEP, center), (4. * STEP, upper)];
    let turns = [upper, lower, lower, upper];
    let mut path = vec![Segment::Move(0., upper)];
    for (ends, turn) in places.windows(2).zip(turns) {
        path.push(quad(ends[0], (ends[1].0 - half, turn), ends[1]));
    }
    let image = java2d::render_path(&path, stroke(color, is_hovered), PERIOD, IMAGE_HEIGHT, scale, cx)?;
    CACHED.with_borrow_mut(|cached| {
        // Both looks in both themes' colors.
        cached.truncate(3);
        cached.insert(0, (key, image.clone()));
    });
    Some(image)
}

/// `draw`: the wave across `area`, an editor with its gutter, on the line whose top is at `top`. It starts at the gutter's
/// side, which is the right one if `mirrored`, so that it goes on into the divider's.
pub(crate) fn paint_wave(
    area: Bounds<Pixels>,
    top: Pixels,
    line_height: f32,
    mirrored: bool,
    color: Hsla,
    is_hovered: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(image) = wave_image(color, is_hovered, window.scale_factor(), cx) else { return };
    // `getStartPhase`.
    let start = if mirrored { f32::from(area.size.width) - STEP } else { STEP };
    let mut x = start.rem_euclid(PERIOD) - PERIOD;
    let y = top + px(vertical_offset(line_height));
    while x < f32::from(area.size.width) {
        let bounds = Bounds::new(point(area.left() + px(x), y), size(px(PERIOD), px(IMAGE_HEIGHT)));
        window.paint_image(bounds, bounds, Default::default(), image.clone(), 0, false).ok();
        x += PERIOD;
    }
}

/// `drawConnectorLine`: from the line at `y1` on the left to the one at `y2` on the right, on a divider `width` wide.
pub fn connector_line(width: f32, y1: f32, y2: f32, line_height: f32) -> Vec<Segment> {
    let align = vertical_offset(line_height) + HEIGHT + GAP;
    let (y1, y2) = (y1 + align, y2 + align);
    let (step, height) = (STEP, HEIGHT);
    // In the mirrored side's scale.
    let start = (-0.5, y1);
    let mut path = vec![Segment::Move(start.0, start.1)];
    let end = (width, y2);
    if (y2 - y1).abs() / width < 0.2 {
        let middle = (width / 2., (y1 + y2) / 2.);
        if width > 5. * step {
            let curves = [
                ((step * 0.5, y1 + height), (step, y1 + height)),
                ((step * 1.5, y1 + height), (step * 2., middle.1)),
                ((step * 2.5, middle.1 - height), (middle.0, middle.1 - height)),
                ((width - step * 2.5, middle.1 - height), (width - step * 2., middle.1)),
                ((width - step * 1.5, y2 + height), (width - step, y2 + height)),
                ((width - step * 0.5, y2 + height), end),
            ];
            let mut from = start;
            for (control, to) in curves {
                path.push(quad(from, control, to));
                from = to;
            }
        } else {
            path.push(quad(start, (middle.0, middle.1 + 2. * height), end));
        }
    } else if y1 > y2 {
        path.push(Segment::Cubic([step * 0.125, y1 + height * 0.125, step * 0.125, y1 + height * 0.5, step * 0.5, y1 + height * 0.5]));
        path.push(Segment::Cubic([width - step * 2., y1 + height * 0.5, width - step * 2., y2 + 2. * height * 2., end.0, end.1]));
    } else {
        let turn = (width - step * 0.5, y2 + height * 0.5);
        path.push(Segment::Cubic([step * 2., y1 + 2. * height * 2., step * 2., turn.1, turn.0, turn.1]));
        path.push(Segment::Cubic([width - step * 0.125, turn.1, width - step * 0.125, y2 + height * 0.125, end.0, end.1]));
    }
    path
}

/// How [`connector_line`] is painted.
pub fn connector_paint(color: Hsla, is_hovered: bool) -> Paint {
    stroke(color, is_hovered)
}
