// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/core-ui/src/ui/BadgeIcon.kt
// - platform/core-ui/src/ui/BadgeDotProvider.kt
// - platform/core-ui/src/ui/icons/HoledIcon.kt
// - platform/core-ui/src/util/IconUtil.kt (colorize, desaturate)
// - platform/core-ui/src/ui/icons/IconWithOverlay.java
// - platform/lang-impl/src/com/intellij/ide/scratch/ScratchFileTypeIcon.java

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

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use gpui::{
    App, DevicePixels, Global, Hsla, ImageSource, IntoElement, ParentElement, Pixels, RenderImage, RenderOnce, SharedString, Styled,
    SvgSize, Window, div, img, px,
};
use jolt_theme::Color;

use crate::{ActiveTheme, Theme};

/// `loadIconCustomVersionOrScale`: `icon`, a 20 pixel one, for a place `size` pixels large. Its 16 pixel version is the plain one,
/// which other sizes are scaled from.
pub fn icon_of_size(icon: impl Into<SharedString>, size: i32) -> SharedString {
    let icon = icon.into();
    if size == 20 { icon } else { icon.replace("@20x20", "").into() }
}

/// How an icon is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct Style {
    disabled: bool,
    /// Its drawing for dark themes whatever the theme (`IconLoader.getDarkIcon`).
    dark: bool,
    /// Drawn as a stroke icon in this color (`toStrokeIcon`), as `0xRRGGBBAA`.
    stroke: Option<u32>,
    /// In shades of this color (`IconUtil.colorize`), as `0xRRGGBBAA`.
    tint: Option<u32>,
    /// What is filled in the first color and lines in the second (`GotItComponentBuilder.adjustIcon`), as `0xRRGGBBAA`.
    parts: Option<(u32, u32)>,
    /// Some tones brighter, or darker below 0 (`IconUtil.brighter`).
    tones: i32,
    /// In grays (`IconUtil.desaturate`).
    desaturated: bool,
    /// The icon drawn over it (`LayeredIcon`).
    mark: Option<&'static str>,
    /// The color of the dot in its corner (`BadgeIcon`), as `0xRRGGBBAA`.
    badge: Option<u32>,
    /// Its left and right swapped.
    mirrored: bool,
}

/// What the paths of scratch files' icons start with, before the path of their type's.
const SCRATCH: &str = "scratch:";

/// The icon of a scratch file whose type has `icon` (`ScratchFileTypeIcon`).
pub fn scratch_icon(icon: &'static str) -> &'static str {
    static ICONS: Mutex<BTreeMap<&str, &str>> = Mutex::new(BTreeMap::new());
    // One for each type of file, kept for good.
    ICONS.lock().unwrap().entry(icon).or_insert_with(|| format!("{SCRATCH}{icon}").leak())
}

/// `IconWithOverlay.paintIcon`: the icon `main` with a hole, and the scratch files' overlay in it.
fn scratch_svg(main: &str, style: Style, sharp: bool, cx: &App) -> Option<Vec<u8>> {
    let style = Style { dark: style.dark, ..Style::default() };
    let [main, overlay] = [main, crate::icons::file_types::SCRATCH].map(|path| icon_svg(path, style, sharp, cx));
    let [main, overlay] = [main?, overlay?].map(|svg| sized(&element(&svg), MARKED_SIZE));
    // `ScratchFileTypeIcon.getOverlayShape`: around the overlay's circle and one pixel more, in the top right corner and a
    // pixel out of it.
    let radius = 3.5 + 1.;
    let (x, y) = (MARKED_SIZE - radius + 1., radius - 1.);
    let area = format!(r#"width="{MARKED_SIZE}" height="{MARKED_SIZE}""#);
    let hole = format!(r#"<rect {area} fill="white"/><circle cx="{x}" cy="{y}" r="{radius}" fill="black"/>"#);
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" {area}><mask id="scratch-hole" maskUnits="userSpaceOnUse" x="0" y="0" {area}>{hole}</mask><g mask="url(#scratch-hole)">{main}</g>{overlay}</svg>"##
    );
    Some(svg.into_bytes())
}

/// Rendered icons by path (or what draws them, see [`drawn`]), scale factor and style, for one theme generation.
#[derive(Default)]
struct IconCache {
    generation: u64,
    images: HashMap<(SharedString, [i32; 2], Style), Option<Arc<RenderImage>>>,
}

impl Global for IconCache {}

/// An icon's drawing in the theme's colors and its style, without its badge, for a `sharp` screen or not.
fn icon_svg(path: &str, style: Style, sharp: bool, cx: &App) -> Option<Vec<u8>> {
    let theme: &Theme = cx.theme();
    let checkbox_palette = jolt_icons::checkbox::in_scope(path).then(|| theme.checkbox_palette());
    let spinning = crate::spinning_icon::frame_svg(path, theme);
    let scratch = path.strip_prefix(SCRATCH);
    let svg: std::borrow::Cow<'static, [u8]> = match style.stroke {
        Some(rgba) => jolt_icons::stroke_icon(path, color_from_u32(rgba)),
        None if let Some(main) = scratch => scratch_svg(main, style, sharp, cx).map(Into::into),
        None if path.starts_with("<svg") => Some(path.as_bytes().to_vec().into()),
        None if jolt_util::machine_path::MachinePath::new(path).is_absolute() => {
            crate::user_icon::svg(path, theme.is_dark() || style.dark, sharp).map(Into::into)
        }
        None if spinning.is_some() => spinning.map(|svg| svg.into_bytes().into()),
        // Check boxes take the theme's palette by element id, switches the colors their elements
        // name; other icons by color.
        None => jolt_icons::load_scaled(path, theme.is_dark() || style.dark, sharp).map(|svg| match checkbox_palette {
            Some(checkbox) => jolt_icons::checkbox::patch_ids(&svg, checkbox).into_owned().into(),
            None if jolt_icons::toggle::in_scope(path) => {
                let colors = theme.defaults();
                jolt_icons::toggle::patch_keys(&svg, |key| colors.color(&format!("ColorPalette.{key}"))).into_owned().into()
            }
            None => jolt_icons::patch_colors(&svg, theme.icon_palette()).into_owned().into(),
        }),
    }?;
    let svg = match style.tint {
        Some(rgba) => jolt_icons::colorize(&svg, color_from_u32(rgba)).into_owned(),
        None if let Some((fill, stroke)) = style.parts => {
            jolt_icons::checkbox::fill_and_stroke(&svg, color_from_u32(fill), color_from_u32(stroke)).into_owned()
        }
        None if style.tones != 0 => jolt_icons::brighten(&svg, style.tones).into_owned(),
        None if style.desaturated => jolt_icons::desaturate(&svg).into_owned(),
        None => svg.into_owned(),
    };
    let svg = match style.mark.and_then(|mark| icon_svg(mark, Style::default(), sharp, cx)) {
        Some(mark) => {
            let [icon, mark] = [&svg, &mark].map(|svg| sized(&element(svg), MARKED_SIZE));
            format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="{MARKED_SIZE}" height="{MARKED_SIZE}">{icon}{mark}</svg>"#)
                .into_bytes()
        }
        None => svg,
    };
    Some(if style.disabled { jolt_icons::gray_out(&svg, &theme.gray_filter()).into_owned() } else { svg })
}

/// The size of the icons that marks are for.
const MARKED_SIZE: f32 = 16.;

/// An SVG file's `<svg>` element.
fn element(svg: &[u8]) -> String {
    let text = String::from_utf8_lossy(svg);
    text[text.find("<svg").unwrap_or(0)..].to_owned()
}

fn render_icon(path: &SharedString, area: gpui::Size<Pixels>, style: Style, window: &Window, cx: &mut App) -> Option<Arc<RenderImage>> {
    let sharp = is_sharp(window);
    render_svg(path, area, style, |cx| icon_svg(path, style, sharp, cx), window, cx)
}

/// `RasterizedImageDataLoader`'s `isRetina`.
fn is_sharp(window: &Window) -> bool {
    window.scale_factor() != 1.
}

/// A drawing that isn't one of the bundled icons, such as the application's own (`AppUIUtil.loadApplicationIcon`), sharp at the
/// size it shows at. `name` tells it from others.
pub fn drawing(name: &'static str, svg: &'static [u8], size: Pixels, window: &Window, cx: &mut App) -> Option<Arc<RenderImage>> {
    drawing_in(name, svg, gpui::size(size, size), window, cx)
}

/// The same for one that isn't square.
pub fn drawing_in(
    name: &'static str,
    svg: &'static [u8],
    area: gpui::Size<Pixels>,
    window: &Window,
    cx: &mut App,
) -> Option<Arc<RenderImage>> {
    render_svg(&name.into(), area, Style::default(), |_| Some(svg.to_vec()), window, cx)
}

/// What `svg` draws, `area` large, with the style's badge; kept for `path` and the style.
fn render_svg(
    path: &SharedString,
    area: gpui::Size<Pixels>,
    style: Style,
    svg: impl FnOnce(&App) -> Option<Vec<u8>>,
    window: &Window,
    cx: &mut App,
) -> Option<Arc<RenderImage>> {
    let scale = window.scale_factor();
    let device = |side: Pixels| (f32::from(side) * scale).round() as i32;
    let device_size = device(area.height);
    let theme: &Theme = cx.theme();
    let generation = theme.generation();
    let badge = Badge::new(theme);

    let cache = cx.default_global::<IconCache>();
    if cache.generation != generation {
        cache.generation = generation;
        cache.images.clear();
    }
    let key = (path.clone(), [device(area.width), device_size], style);
    if let Some(image) = cache.images.get(&key) {
        return image.clone();
    }

    let own = area.map(f32::from);
    let image = svg(cx).and_then(|svg| {
        let svg = if style.mirrored { mirror(&svg, own) } else { svg };
        let svg = match style.badge {
            Some(color) => badge.draw(&svg, own, color),
            None => svg,
        };
        let renderer = cx.svg_renderer();
        let factor = supersampling(device_size);
        let bounds = if style.badge.is_some() { badge.combined_bounds(own) } else { gpui::Bounds::new(gpui::point(0., 0.), own) };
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

/// An icon's pixels at a size, row by row, for a picture that something else than a window shows.
pub(crate) fn pixels(path: &str, side: usize, cx: &mut App) -> Option<Vec<Color>> {
    let svg = icon_svg(path, Style::default(), true, cx)?;
    let renderer = cx.svg_renderer();
    let factor = supersampling(side as i32);
    let image = renderer
        .parse_svg(&svg)
        .and_then(|parsed| {
            renderer.render_parsed(
                &parsed,
                SvgSize::ExactSize(gpui::size(DevicePixels(side as i32 * factor), DevicePixels(side as i32 * factor))),
            )
        })
        .map_err(|error| log::warn!("cannot render icon {path}: {error}"))
        .ok()?;
    let image = if factor > 1 { average_down(&image, factor)? } else { image };
    Some(image.as_bytes(0)?.chunks_exact(4).map(|pixel| Color::rgba(pixel[2], pixel[1], pixel[0], pixel[3])).collect())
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
    fn combined_bounds(&self, size: gpui::Size<f32>) -> gpui::Bounds<f32> {
        let (x, y, radius) = (size.width * self.x, size.height * self.y, size.width.min(size.height) * (self.radius + self.border));
        let (left, top) = ((x - radius).floor().min(0.), (y - radius).floor().min(0.));
        let (right, bottom) = ((x + radius).ceil().max(size.width), (y + radius).ceil().max(size.height));
        gpui::Bounds::new(gpui::point(left, top), gpui::size(right - left, bottom - top))
    }

    /// `HoledIcon.paintIcon`: the icon `svg`, drawn `size` large, with the dot in `color` over it
    /// and a hole cut around the dot, filling the combined bounds.
    fn draw(&self, svg: &[u8], size: gpui::Size<f32>, color: u32) -> Vec<u8> {
        let bounds = self.combined_bounds(size);
        let (left, top, width, height) = (bounds.origin.x, bounds.origin.y, bounds.size.width, bounds.size.height);
        let (x, y) = (size.width * self.x, size.height * self.y);
        let least = size.width.min(size.height);
        let (hole, dot) = (least * (self.radius + self.border), least * self.radius);
        let (rgb, alpha) = (color >> 8, (color & 0xFF) as f32 / 255.);
        // The icon at its size, whatever its own is.
        let icon = sized_to(&element(svg), size);
        let area = format!(r#"x="{left}" y="{top}" width="{width}" height="{height}""#);
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="{left} {top} {width} {height}"><mask id="badge-hole" maskUnits="userSpaceOnUse" {area}><rect {area} fill="white"/><circle cx="{x}" cy="{y}" r="{hole}" fill="black"/></mask><g mask="url(#badge-hole)">{icon}</g><circle cx="{x}" cy="{y}" r="{dot}" fill="#{rgb:06x}" fill-opacity="{alpha}"/></svg>"##
        )
        .into_bytes()
    }
}

/// The icon `svg`, drawn `size` large, with its left and right swapped.
fn mirror(svg: &[u8], size: gpui::Size<f32>) -> Vec<u8> {
    let (icon, width, height) = (sized_to(&element(svg), size), size.width, size.height);
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}"><g transform="translate({width} 0) scale(-1 1)">{icon}</g></svg>"#
    )
    .into_bytes()
}

/// The `<svg>` element at the start of `svg` made `size` large, its drawing scaled to that by its
/// view box, which it is given from its width and height if it has none.
fn sized(svg: &str, size: f32) -> String {
    sized_to(svg, gpui::size(size, size))
}

fn sized_to(svg: &str, size: gpui::Size<f32>) -> String {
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
    format!(r#"{tag} width="{}" height="{}" viewBox="{view}"{}"#, size.width, size.height, &svg[end..])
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

/// A bundled PNG as gpui draws it, in its BGRA order.
pub fn png_image(png: &[u8]) -> Option<Arc<RenderImage>> {
    let mut pixels = image::load_from_memory_with_format(png, image::ImageFormat::Png).ok()?.to_rgba8();
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])))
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

/// What `svg` draws, in its own colors.
pub(crate) fn drawn(svg: String) -> Icon {
    icon(svg)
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

    /// `IconLoader.getDarkIcon`: as in a dark theme, for a selection's background.
    pub fn dark(mut self) -> Self {
        self.style.dark = true;
        self
    }

    /// Draws the icon in grays (`IconUtil.desaturate`).
    pub fn desaturated(mut self, desaturated: bool) -> Self {
        self.style.desaturated = desaturated;
        self
    }

    /// Adds a dot in `color` at the top right, the icon cut out around it
    /// (`IconManager.withIconBadge`). The dot reaches past the icon, which grows by that.
    pub fn badge(mut self, color: Hsla) -> Self {
        self.style.badge = Some(color_to_u32(color));
        self
    }

    /// Swaps the icon's left and right, as in an editor whose gutter is on its right (`setMirrorTransformIfNeeded`).
    pub fn mirrored(mut self, mirrored: bool) -> Self {
        self.style.mirrored = mirrored;
        self
    }

    /// Draws `mark` over the icon (`LayeredIcon`).
    pub fn marked(mut self, mark: Option<&'static str>) -> Self {
        self.style.mark = mark;
        self
    }

    /// Draws the icon in shades of `color` (`IconUtil.colorize`).
    pub fn tint(mut self, color: Hsla) -> Self {
        self.style.tint = Some(color_to_u32(color));
        self
    }

    /// Draws what the icon fills in one color, and its lines in another (`GotItComponentBuilder.adjustIcon`).
    pub fn fill_and_stroke(mut self, fill: Hsla, stroke: Hsla) -> Self {
        self.style.parts = Some((color_to_u32(fill), color_to_u32(stroke)));
        self
    }

    /// Some tones brighter in a dark theme and darker in a light one, for a hovered button without a background.
    pub fn stronger(mut self, tones: i32, cx: &App) -> Self {
        self.style.tones = if cx.theme().is_dark() { tones } else { -tones };
        self
    }

    /// Draws the icon as outlines in `color` (`toStrokeIcon`), as IntelliJ does for icons on a
    /// colored background, such as a selected tool window button.
    pub fn stroke(mut self, color: Hsla) -> Self {
        self.style.stroke = Some(color_to_u32(color));
        self
    }
}

/// How large an icon of `size` is with its badge.
pub fn badged_size(size: gpui::Size<Pixels>, cx: &App) -> gpui::Size<Pixels> {
    Badge::new(cx.theme()).combined_bounds(size.map(f32::from)).size.map(px)
}

/// Icons beside each other as one (`RowIcon`), which can have a badge.
#[derive(IntoElement)]
pub struct IconRow {
    icons: Vec<Icon>,
    gap: Pixels,
    badge: Option<Hsla>,
}

pub fn icon_row(icons: Vec<Icon>, gap: Pixels) -> IconRow {
    IconRow { icons, gap, badge: None }
}

impl IconRow {
    pub fn badge(mut self, color: Option<Hsla>) -> Self {
        self.badge = color;
        self
    }

    fn own_size(&self) -> gpui::Size<Pixels> {
        let width = self.icons.iter().map(|icon| icon.size.width).sum::<Pixels>();
        let height = self.icons.iter().map(|icon| icon.size.height).fold(px(0.), Pixels::max);
        gpui::size(width + self.gap * self.icons.len().saturating_sub(1), height)
    }

    pub fn size(&self, cx: &App) -> gpui::Size<Pixels> {
        if self.badge.is_some() { badged_size(self.own_size(), cx) } else { self.own_size() }
    }
}

impl RenderOnce for IconRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (own, size) = (self.own_size(), self.size(cx));
        let name = self.icons.iter().map(|icon| format!("{}{:?}", icon.path, icon.style)).collect::<Vec<_>>().join(",");
        let style = Style { badge: self.badge.map(color_to_u32), ..Default::default() };
        let (icons, gap, sharp) = (&self.icons, f32::from(self.gap), is_sharp(window));
        let draw = |cx: &App| {
            let mut x = 0.;
            let mut drawn = String::new();
            for icon in icons {
                let size = icon.size.map(f32::from);
                let svg = sized_to(&element(&icon_svg(&icon.path, icon.style, sharp, cx)?), size);
                drawn += &format!(r#"<g transform="translate({x} 0)">{svg}</g>"#);
                x += size.width + gap;
            }
            let (width, height) = (f32::from(own.width), f32::from(own.height));
            Some(format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}">{drawn}</svg>"#).into_bytes())
        };
        let image = render_svg(&name.into(), own, style, draw, window, cx);
        div().w(size.width).h(size.height).flex_none().children(image.map(|image| img(ImageSource::Render(image)).size_full()))
    }
}

impl RenderOnce for Icon {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        match render_icon(&self.path, self.size, self.style, window, cx) {
            Some(image) => {
                let size = match self.style.badge {
                    Some(_) => badged_size(self.size, cx),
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
        let bounds = badge.combined_bounds(gpui::size(16., 16.));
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
