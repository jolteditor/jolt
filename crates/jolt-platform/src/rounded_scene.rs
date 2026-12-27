//! What a popup's window shows with its corners rounded and a border along them, which the Java runtime does for IntelliJ on Wayland
//! (`WindowRoundedCornersManager.setRoundedCorners`). The system doesn't round windows there, and gpui clips to rectangles only.

use gpui::{Bounds, ContentMask, Corners, Edges, Hsla, Pixels, Quad, ScaledPixels, Scene, Size, point, px, transparent_black};

/// Over everything else. `Scene::batches` takes the highest number for the end of a list.
const LAST_ORDER: u32 = u32::MAX - 1;

/// How the corners of a window look, in the window's own units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RoundedCorners {
    pub radius: Pixels,
    pub border: Option<Hsla>,
}

impl RoundedCorners {
    /// `scene` of a window `size` large, with its corners rounded.
    pub fn apply(self, scene: &Scene, size: Size<Pixels>, scale: f32) -> Scene {
        let window = Bounds::new(point(px(0.), px(0.)), size).scale(scale);
        let radius = f32::from(self.radius) * scale;
        let mut rounded = Scene::default();
        rounded.shadows.extend_from_slice(&scene.shadows);
        rounded.quads.extend(scene.quads.iter().map(|quad| rounded_quad(*quad, window, radius)));
        rounded.paths.extend_from_slice(&scene.paths);
        rounded.underlines.extend_from_slice(&scene.underlines);
        rounded.monochrome_sprites.extend_from_slice(&scene.monochrome_sprites);
        rounded.subpixel_sprites.extend_from_slice(&scene.subpixel_sprites);
        rounded.polychrome_sprites.extend_from_slice(&scene.polychrome_sprites);
        rounded.surfaces.extend_from_slice(&scene.surfaces);
        rounded.native_views.extend_from_slice(&scene.native_views);
        if let Some(border_color) = self.border {
            rounded.quads.push(Quad {
                order: LAST_ORDER,
                bounds: window,
                content_mask: ContentMask { bounds: window },
                background: transparent_black().into(),
                border_color,
                corner_radii: Corners::all(ScaledPixels::from(radius)),
                border_widths: Edges::all(ScaledPixels::from(scale.max(1.).floor())),
                ..Default::default()
            });
        }
        rounded
    }
}

/// A rectangle that reaches into one of the window's corners is rounded there, by less the farther it is from the corner.
fn rounded_quad(mut quad: Quad, window: Bounds<ScaledPixels>, radius: f32) -> Quad {
    let shown = quad.bounds.intersect(&quad.content_mask.bounds).intersect(&window);
    let value = |pixels: ScaledPixels| pixels.as_f32();
    let left = value(shown.left() - window.left());
    let top = value(shown.top() - window.top());
    let right = value(window.right() - shown.right());
    let bottom = value(window.bottom() - shown.bottom());
    let at = |across: f32, down: f32| (radius - across.max(down)).max(0.);
    let corners = [at(left, top), at(right, top), at(right, bottom), at(left, bottom)];
    if shown.is_empty() || corners == [0.; 4] {
        return quad;
    }
    // The part cut off had the corners.
    if shown != quad.bounds && quad.border_widths == Edges::default() && quad.background.as_solid().is_some() {
        let kept = |is_kept: bool, own: ScaledPixels| if is_kept { own } else { ScaledPixels::default() };
        let (own, all) = (quad.corner_radii, quad.bounds);
        let (is_left, is_top) = (shown.left() == all.left(), shown.top() == all.top());
        let (is_right, is_bottom) = (shown.right() == all.right(), shown.bottom() == all.bottom());
        quad.corner_radii = Corners {
            top_left: kept(is_left && is_top, own.top_left),
            top_right: kept(is_right && is_top, own.top_right),
            bottom_right: kept(is_right && is_bottom, own.bottom_right),
            bottom_left: kept(is_left && is_bottom, own.bottom_left),
        };
        quad.bounds = shown;
    }
    let own = quad.corner_radii;
    let larger = |own: ScaledPixels, wanted: f32| ScaledPixels::from(value(own).max(wanted));
    quad.corner_radii = Corners {
        top_left: larger(own.top_left, corners[0]),
        top_right: larger(own.top_right, corners[1]),
        bottom_right: larger(own.bottom_right, corners[2]),
        bottom_left: larger(own.bottom_left, corners[3]),
    };
    quad
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{black, size, white};

    fn quad(x: f32, y: f32, width: f32, height: f32) -> Quad {
        let bounds = Bounds::new(point(px(x), px(y)), size(px(width), px(height))).scale(1.);
        Quad { order: 3, bounds, content_mask: ContentMask { bounds }, background: white().into(), ..Default::default() }
    }

    fn radii(quad: &Quad) -> [f32; 4] {
        let radii = quad.corner_radii.map(|radius| radius.as_f32());
        [radii.top_left, radii.top_right, radii.bottom_right, radii.bottom_left]
    }

    #[test]
    fn what_is_in_a_corner_is_rounded() {
        let mut scene = Scene::default();
        // The background, a header, a row lower down, and a list that is cut off at the bottom.
        let mut list = quad(0., 40., 200., 500.);
        list.content_mask.bounds.size.height = ScaledPixels::from(60.);
        scene.quads = vec![quad(0., 0., 200., 100.), quad(0., 0., 200., 40.), quad(5., 45., 190., 20.), list];
        let corners = RoundedCorners { radius: px(8.), border: Some(black()) };
        let rounded = corners.apply(&scene, size(px(200.), px(100.)), 1.);
        let found = rounded.quads.iter().map(radii).collect::<Vec<_>>();
        assert_eq!(found, [[8.; 4], [8., 8., 0., 0.], [0.; 4], [0., 0., 8., 8.], [8.; 4]]);
        assert_eq!(rounded.quads[3].bounds.bottom().as_f32(), 100.);
        // The border is over all of it, and drawn.
        let drawn = rounded.batches().map(|batch| match batch {
            gpui::PrimitiveBatch::Quads(range) => range.len(),
            _ => 0,
        });
        assert_eq!(drawn.sum::<usize>(), 5);
        assert_eq!((rounded.quads[4].order, rounded.quads[4].border_color), (LAST_ORDER, black()));
    }
}
