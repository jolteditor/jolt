//! Icons: SVGs from `jolt-icons`, recolored for the active theme and rasterized at the
//! window's scale factor. gpui's own `svg()` element paints a single color, which would flatten
//! IntelliJ's multicolor icons, so icons are rendered to images instead.
//!
//! Icons are rasterized at exactly their size in device pixels, so the image maps one to one onto
//! the screen. gpui's default renders at twice the size and stores straight alpha; scaling that
//! down filters the transparent edge pixels in and darkens every anti-aliased edge.
//!
//! Each pixel takes the share of its area the shapes cover, as Java2D's renderer (Marlin) gives
//! IntelliJ's icons: the SVG is rasterized several times larger and averaged down. Drawn at its
//! size, a stroke a pixel wide or thinner is a hairline to tiny-skia, which spreads a pixel of
//! coverage over each row it crosses rather than the stroke's area.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{
    App, DevicePixels, Global, Hsla, ImageSource, IntoElement, Pixels, RenderImage, RenderOnce, SharedString, Styled, SvgSize, Window, div,
    img, px,
};
use jolt_theme::Color;

use crate::{ActiveTheme, Theme};

/// How an icon is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct Style {
    disabled: bool,
    /// Drawn as a stroke icon in this color (`toStrokeIcon`), as `0xRRGGBBAA`.
    stroke: Option<u32>,
}

/// Rendered icons by path, scale factor and style, for one theme generation.
#[derive(Default)]
struct IconCache {
    generation: u64,
    images: HashMap<(SharedString, i32, Style), Option<Arc<RenderImage>>>,
}

impl Global for IconCache {}

fn render_icon(path: &SharedString, size: Pixels, style: Style, window: &Window, cx: &mut App) -> Option<Arc<RenderImage>> {
    let scale = window.scale_factor();
    let device_size = (f32::from(size) * scale).round() as i32;
    let theme: &Theme = cx.theme();
    let generation = theme.generation();
    let dark = theme.is_dark();
    let palette: Vec<_> = theme.icon_palette().to_vec();
    let checkbox_palette = jolt_icons::checkbox::in_scope(path).then(|| theme.checkbox_palette().clone());
    let gray_filter = theme.gray_filter();
    let spinning = crate::spinning_icon::frame_svg(path, theme);

    let cache = cx.default_global::<IconCache>();
    if cache.generation != generation {
        cache.generation = generation;
        cache.images.clear();
    }
    let key = (path.clone(), device_size, style);
    if let Some(image) = cache.images.get(&key) {
        return image.clone();
    }

    let svg = match style.stroke {
        Some(rgba) => jolt_icons::stroke_icon(path, color_from_u32(rgba)),
        None if spinning.is_some() => spinning.map(|svg| svg.into_bytes().into()),
        // Check boxes take the theme's palette by element id; other icons by color.
        None => jolt_icons::load(path, dark).map(|svg| match &checkbox_palette {
            Some(checkbox) => jolt_icons::checkbox::patch_ids(&svg, checkbox).into_owned().into(),
            None => jolt_icons::patch_colors(&svg, &palette).into_owned().into(),
        }),
    };
    let image = svg.and_then(|svg| {
        let svg = if style.disabled { jolt_icons::gray_out(&svg, &gray_filter).into_owned() } else { svg.into_owned() };
        let renderer = cx.svg_renderer();
        let factor = supersampling(device_size);
        let large = device_size * factor;
        let exact = SvgSize::ExactSize(gpui::size(DevicePixels(large), DevicePixels(large)));
        renderer
            .parse_svg(&svg)
            .and_then(|parsed| renderer.render_parsed(&parsed, exact))
            .map_err(|error| log::warn!("cannot render icon {path}: {error}"))
            .ok()
            .and_then(|image| if factor > 1 { average_down(&image, factor) } else { Some(image) })
    });
    if image.is_none() {
        log::warn!("missing icon {path}");
    }
    cx.default_global::<IconCache>().images.insert(key, image.clone());
    image
}

/// How many times larger an icon is rasterized: Marlin's 8 subpixel rows (`subPixel_log2_Y` 3),
/// fewer for large icons.
pub(crate) fn supersampling(device_size: i32) -> i32 {
    (512 / device_size.max(1)).clamp(1, 8)
}

/// Averages each `factor` by `factor` block of straight-alpha BGRA pixels into one, weighting the
/// colors by their alpha: the share of the pixel each color covers.
pub(crate) fn average_down(image: &RenderImage, factor: i32) -> Option<Arc<RenderImage>> {
    let size = image.size(0);
    let bytes = image.as_bytes(0)?;
    let (width, height) = (i32::from(size.width) as usize, i32::from(size.height) as usize);
    let averaged = average_bgra(bytes, width, height, factor as usize);
    let buffer = image::RgbaImage::from_raw((width / factor as usize) as u32, (height / factor as usize) as u32, averaged)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])))
}

/// The box filter of [`average_down`] over a straight-alpha image of `width` by `height`.
fn average_bgra(bytes: &[u8], width: usize, height: usize, factor: usize) -> Vec<u8> {
    let (out_width, out_height) = (width / factor, height / factor);
    let mut out = vec![0u8; out_width * out_height * 4];
    let samples = (factor * factor) as f32;
    for y in 0..out_height {
        for x in 0..out_width {
            let mut sum = [0f32; 4];
            for sy in 0..factor {
                let row = (y * factor + sy) * width;
                for sx in 0..factor {
                    let i = (row + x * factor + sx) * 4;
                    let alpha = bytes[i + 3] as f32;
                    for channel in 0..3 {
                        sum[channel] += bytes[i + channel] as f32 * alpha;
                    }
                    sum[3] += alpha;
                }
            }
            let o = (y * out_width + x) * 4;
            if sum[3] > 0. {
                for channel in 0..3 {
                    out[o + channel] = (sum[channel] / sum[3]).round().clamp(0., 255.) as u8;
                }
                out[o + 3] = (sum[3] / samples).round().clamp(0., 255.) as u8;
            }
        }
    }
    out
}

fn color_to_u32(color: Hsla) -> u32 {
    let rgba = color.to_rgb();
    let channel = |value: f32| (value.clamp(0., 1.) * 255.).round() as u32;
    channel(rgba.r) << 24 | channel(rgba.g) << 16 | channel(rgba.b) << 8 | channel(rgba.a)
}

fn color_from_u32(rgba: u32) -> Color {
    Color::rgba((rgba >> 24) as u8, (rgba >> 16) as u8, (rgba >> 8) as u8, rgba as u8)
}

/// An icon from `jolt-icons`, 16px unless sized otherwise.
#[derive(IntoElement)]
pub struct Icon {
    path: SharedString,
    size: Pixels,
    style: Style,
}

pub fn icon(path: impl Into<SharedString>) -> Icon {
    Icon { path: path.into(), size: px(16.), style: Style::default() }
}

impl Icon {
    pub fn size(mut self, size: Pixels) -> Self {
        self.size = size;
        self
    }

    /// Shows the icon's disabled look: its colors through the theme's gray filter
    /// (`IconLoader.getDisabledIcon`).
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.style.disabled = disabled;
        self
    }

    /// Draws the icon as outlines in `color` (`toStrokeIcon`), as IntelliJ does for icons on a
    /// colored background, such as a selected tool window button.
    pub fn stroke(mut self, color: Hsla) -> Self {
        self.style.stroke = Some(color_to_u32(color));
        self
    }
}

impl RenderOnce for Icon {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        match render_icon(&self.path, self.size, self.style, window, cx) {
            Some(image) => img(ImageSource::Render(image)).size(self.size).flex_none().into_any_element(),
            None => div().size(self.size).flex_none().into_any_element(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn averaging_weights_colors_by_coverage() {
        // A 2x2 block, one opaque white pixel and three transparent: a quarter-covered white pixel.
        let bytes = [255, 255, 255, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        assert_eq!(average_bgra(&bytes, 2, 2, 2), [255, 255, 255, 64]);
        // Half red and half blue, both opaque: an opaque even mix.
        let bytes = [0, 0, 255, 255, 255, 0, 0, 255, 0, 0, 255, 255, 255, 0, 0, 255];
        assert_eq!(average_bgra(&bytes, 2, 2, 2), [128, 0, 128, 255]);
    }
}
