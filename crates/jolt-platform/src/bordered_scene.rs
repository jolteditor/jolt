//! What a popup's window shows with a border along its round corners, which the Java runtime draws for IntelliJ on Wayland
//! (`WindowRoundedCornersManager.setRoundedCorners`).

use gpui::{Bounds, ContentMask, Corners, Edges, Hsla, Pixels, Quad, ScaledPixels, Scene, Size, point, px, transparent_black};

/// Over everything else. `Scene::batches` takes the highest number for the end of a list.
const LAST_ORDER: u32 = u32::MAX - 1;

/// `scene` of a window `size` large, with a line around it. gpui rounds the window itself (`set_corner_clip`).
pub fn bordered(scene: &Scene, size: Size<Pixels>, scale: f32, radius: Pixels, color: Hsla) -> Scene {
    let window = Bounds::new(point(px(0.), px(0.)), size).scale(scale);
    let mut bordered = Scene::default();
    bordered.shadows.extend_from_slice(&scene.shadows);
    bordered.quads.extend_from_slice(&scene.quads);
    bordered.paths.extend_from_slice(&scene.paths);
    bordered.underlines.extend_from_slice(&scene.underlines);
    bordered.monochrome_sprites.extend_from_slice(&scene.monochrome_sprites);
    bordered.subpixel_sprites.extend_from_slice(&scene.subpixel_sprites);
    bordered.polychrome_sprites.extend_from_slice(&scene.polychrome_sprites);
    bordered.surfaces.extend_from_slice(&scene.surfaces);
    bordered.native_views.extend_from_slice(&scene.native_views);
    bordered.quads.push(Quad {
        order: LAST_ORDER,
        bounds: window,
        content_mask: ContentMask { bounds: window },
        background: transparent_black().into(),
        border_color: color,
        corner_radii: Corners::all(radius.scale(scale)),
        border_widths: Edges::all(ScaledPixels::from(scale.max(1.).floor())),
        ..Default::default()
    });
    bordered
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{black, size, white};

    #[test]
    fn the_border_is_over_everything() {
        let bounds = Bounds::new(point(px(0.), px(0.)), size(px(200.), px(100.))).scale(1.);
        let mut scene = Scene::default();
        scene.quads =
            vec![Quad { order: 3, bounds, content_mask: ContentMask { bounds }, background: white().into(), ..Default::default() }];
        let bordered = bordered(&scene, size(px(200.), px(100.)), 1., px(8.), black());
        let drawn = bordered.batches().map(|batch| match batch {
            gpui::PrimitiveBatch::Quads(range) => range.len(),
            _ => 0,
        });
        assert_eq!(drawn.sum::<usize>(), 2);
        let border = &bordered.quads[1];
        assert_eq!((border.order, border.border_color, border.corner_radii), (LAST_ORDER, black(), Corners::all(px(8.).scale(1.))));
    }
}
