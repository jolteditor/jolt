// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/core-ui/src/ui/BadgeIcon.kt
// - platform/core-ui/src/ui/BadgeDotProvider.kt
// - platform/core-ui/src/ui/icons/HoledIcon.kt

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
    /// The color of the dot in its corner (`BadgeIcon`), as `0xRRGGBBAA`.
    badge: Option<u32>,
}

/// Rendered icons by path, scale factor and style, for one theme generation.
#[derive(Default)]
struct IconCache {
    generation: u64,
    images: HashMap<(SharedString, [i32; 2], Style), Option<Arc<RenderImage>>>,
}

impl Global for IconCache {}

fn render_icon(path: &SharedString, area: gpui::Size<Pixels>, style: Style, window: &Window, cx: &mut App) -> Option<Arc<RenderImage>> {
    let scale = window.scale_factor();
    let size = area.width;
    let device = |side: Pixels| (f32::from(side) * scale).round() as i32;
    let device_size = device(size);
    let theme: &Theme = cx.theme();
    let generation = theme.generation();
    let dark = theme.is_dark();
    let palette: Vec<_> = theme.icon_palette().to_vec();
    let checkbox_palette = jolt_icons::checkbox::in_scope(path).then(|| theme.checkbox_palette().clone());
    let gray_filter = theme.gray_filter();
    let spinning = crate::spinning_icon::frame_svg(path, theme);
    let badge = Badge::new(theme);

    let cache = cx.default_global::<IconCache>();
    if cache.generation != generation {
        cache.generation = generation;
        cache.images.clear();
    }
    let key = (path.clone(), [device_size, device(area.height)], style);
    if let Some(image) = cache.images.get(&key) {
        return image.clone();
    }

    let svg = match style.stroke {
        Some(rgba) => jolt_icons::stroke_icon(path, color_from_u32(rgba)),
        None if spinning.is_some() => spinning.map(|svg| svg.into_bytes().into()),
        // Check boxes take the theme's palette by element id, switches the colors their elements
        // name; other icons by color.
        None => jolt_icons::load(path, dark).map(|svg| match &checkbox_palette {
            Some(checkbox) => jolt_icons::checkbox::patch_ids(&svg, checkbox).into_owned().into(),
            None if jolt_icons::toggle::in_scope(path) => {
                let colors = cx.theme().defaults();
                jolt_icons::toggle::patch_keys(&svg, |key| colors.color(&format!("ColorPalette.{key}"))).into_owned().into()
            }
            None => jolt_icons::patch_colors(&svg, &palette).into_owned().into(),
        }),
    };
    let image = svg.and_then(|svg| {
        let svg = if style.disabled { jolt_icons::gray_out(&svg, &gray_filter).into_owned() } else { svg.into_owned() };
        let svg = match style.badge {
            Some(color) => badge.draw(&svg, f32::from(size), color),
            None => svg,
        };
        let renderer = cx.svg_renderer();
        let factor = supersampling(device_size);
        let bounds = if style.badge.is_some() {
            badge.combined_bounds(f32::from(size))
        } else {
            gpui::Bounds::new(gpui::point(0., 0.), gpui::size(f32::from(size), f32::from(area.height)))
        };
        let exact = SvgSize::ExactSize(bounds.size.map(|side| DevicePixels((side * scale).round() as i32 * factor)));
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

/// `BadgeDotProvider`: a badge's dot, in shares of the icon's size.
#[derive(Clone, Copy)]
struct Badge {
    x: f32,
    y: f32,
    radius: f32,
    border: f32,
}

impl Badge {
    fn new(theme: &Theme) -> Self {
        let share = |key, default| theme.float(key, default) / 20.;
        Self {
            x: share("IconBadge.dotX", 16.5),
            y: share("IconBadge.dotY", 3.5),
            radius: share("IconBadge.dotRadius", 3.5),
            border: share("IconBadge.borderWidth", 1.5),
        }
    }

    /// `HoledIcon.combinedBounds`: the icon, `size` large at the origin, and the hole's whole
    /// pixels, which reach past it. The badged icon is as large as both.
    fn combined_bounds(&self, size: f32) -> gpui::Bounds<f32> {
        let (x, y, radius) = (size * self.x, size * self.y, size * (self.radius + self.border));
        let (left, top) = ((x - radius).floor().min(0.), (y - radius).floor().min(0.));
        let (right, bottom) = ((x + radius).ceil().max(size), (y + radius).ceil().max(size));
        gpui::Bounds::new(gpui::point(left, top), gpui::size(right - left, bottom - top))
    }

    /// `HoledIcon.paintIcon`: the icon `svg`, drawn `size` large, with the dot in `color` over it
    /// and a hole cut around the dot, filling the combined bounds.
    fn draw(&self, svg: &[u8], size: f32, color: u32) -> Vec<u8> {
        let text = String::from_utf8_lossy(svg);
        let Some(start) = text.find("<svg") else { return svg.to_vec() };
        let bounds = self.combined_bounds(size);
        let (left, top, width, height) = (bounds.origin.x, bounds.origin.y, bounds.size.width, bounds.size.height);
        let (x, y) = (size * self.x, size * self.y);
        let (hole, dot) = (size * (self.radius + self.border), size * self.radius);
        let (rgb, alpha) = (color >> 8, (color & 0xFF) as f32 / 255.);
        // The icon at its size, whatever its own is.
        let icon = sized(&text[start..], size);
        let area = format!(r#"x="{left}" y="{top}" width="{width}" height="{height}""#);
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="{left} {top} {width} {height}"><mask id="badge-hole" maskUnits="userSpaceOnUse" {area}><rect {area} fill="white"/><circle cx="{x}" cy="{y}" r="{hole}" fill="black"/></mask><g mask="url(#badge-hole)">{icon}</g><circle cx="{x}" cy="{y}" r="{dot}" fill="#{rgb:06x}" fill-opacity="{alpha}"/></svg>"##
        )
        .into_bytes()
    }
}

/// The `<svg>` element at the start of `svg` made `size` large, its drawing scaled to that by its
/// view box, which it is given from its width and height if it has none.
fn sized(svg: &str, size: f32) -> String {
    let end = svg.find('>').unwrap_or(svg.len());
    let mut tag = svg[..end].to_owned();
    let mut take = |name: &str| {
        let start = tag.find(&format!(" {name}=\""))?;
        let value = start + name.len() + 3;
        let close = value + tag[value..].find('"')?;
        let taken = tag[value..close].to_owned();
        tag.replace_range(start..close + 1, "");
        Some(taken)
    };
    let (width, height, view) = (take("width"), take("height"), take("viewBox"));
    let side = |side: Option<String>| side.map_or("16".to_owned(), |side| side.trim_end_matches("px").to_owned());
    let view = view.unwrap_or_else(|| format!("0 0 {} {}", side(width), side(height)));
    format!(r#"{tag} width="{size}" height="{size}" viewBox="{view}"{}"#, &svg[end..])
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
    size: gpui::Size<Pixels>,
    style: Style,
}

pub fn icon(path: impl Into<SharedString>) -> Icon {
    Icon { path: path.into(), size: gpui::size(px(16.), px(16.)), style: Style::default() }
}

impl Icon {
    pub fn size(self, size: Pixels) -> Self {
        self.area(size, size)
    }

    /// The size of an icon that isn't square.
    pub fn area(mut self, width: Pixels, height: Pixels) -> Self {
        self.size = gpui::size(width, height);
        self
    }

    /// Shows the icon's disabled look: its colors through the theme's gray filter
    /// (`IconLoader.getDisabledIcon`).
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.style.disabled = disabled;
        self
    }

    /// Adds a dot in `color` at the top right, the icon cut out around it
    /// (`IconManager.withIconBadge`). The dot reaches past the icon, which grows by that.
    pub fn badge(mut self, color: Hsla) -> Self {
        self.style.badge = Some(color_to_u32(color));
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
            Some(image) => {
                let size = match self.style.badge {
                    Some(_) => Badge::new(cx.theme()).combined_bounds(f32::from(self.size.width)).size.map(px),
                    None => self.size,
                };
                img(ImageSource::Render(image)).w(size.width).h(size.height).flex_none().into_any_element()
            }
            None => div().w(self.size.width).h(self.size.height).flex_none().into_any_element(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_badge_enlarges_its_icon() {
        let badge = Badge { x: 16.5 / 20., y: 3.5 / 20., radius: 3.5 / 20., border: 1.5 / 20. };
        let bounds = badge.combined_bounds(16.);
        assert_eq!((bounds.origin.x, bounds.origin.y, bounds.size.width, bounds.size.height), (0., -2., 18., 18.));
        assert_eq!(
            sized(r#"<svg width="13" height="13" fill="none"><path/></svg>"#, 16.),
            r#"<svg fill="none" width="16" height="16" viewBox="0 0 13 13"><path/></svg>"#
        );
    }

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
