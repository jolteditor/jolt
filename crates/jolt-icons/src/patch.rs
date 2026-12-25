//! Replaces colors inside SVG icons, the job IntelliJ's `SvgAttributePatcher` does for a theme's
//! `icons.ColorPalette`. New UI icons draw with a few fixed colors (for example `#CED0D6` for
//! strokes in dark icons) that a theme can map to its own.

use std::borrow::Cow;

use jolt_theme::Color;

use crate::GrayFilter;

const ATTRIBUTES: [(&str, &str); 3] = [("fill=\"", "fill-opacity"), ("stroke=\"", "stroke-opacity"), ("stop-color=\"", "stop-opacity")];

/// Returns `svg` with every `fill`, `stroke` and `stop-color` attribute whose color appears as a
/// `from` color in `palette` replaced by its `to` color. A `to` color with alpha also gets the
/// matching opacity attribute. Returns the input unchanged when nothing matches.
pub fn patch_colors<'a>(svg: &'a [u8], palette: &[(Color, Color)]) -> Cow<'a, [u8]> {
    if palette.is_empty() {
        return Cow::Borrowed(svg);
    }
    map_colors(svg, |color| palette.iter().find(|(from, _)| same_rgb(*from, color)).map(|(_, to)| *to))
}

/// Returns `svg` with its colors passed through `filter`, the disabled look of an icon.
pub fn gray_out<'a>(svg: &'a [u8], filter: &GrayFilter) -> Cow<'a, [u8]> {
    map_colors(svg, |color| Some(filter.filter(color)))
}

/// An SVG's colors as shades of `color` (`IconUtil.colorize`'s `ColorFilter`, which keeps the
/// brightness): each has its hue and saturation, and its brightness times the color's own.
pub fn colorize(svg: &[u8], color: Color) -> Cow<'_, [u8]> {
    map_colors(svg, |own| {
        let brightness = f32::from(own.r.max(own.g).max(own.b)) / 255.;
        let channel = |value: u8| (f32::from(value) * brightness + 0.5) as u8;
        Some(Color::rgba(channel(color.r), channel(color.g), channel(color.b), own.a))
    })
}

/// An SVG's colors some tones brighter (`IconUtil.brighter`, `ColorUtil.hackBrightness` with 1.1), or darker below 0.
pub fn brighten(svg: &[u8], tones: i32) -> Cow<'_, [u8]> {
    map_colors(svg, |own| {
        let most = f32::from(own.r.max(own.g).max(own.b));
        // The brightness in HSB is the strongest channel, which the others keep their share of.
        let factor = 1.1f32.powi(tones).min(255. / most.max(1.));
        let channel = |value: u8| (f32::from(value) * factor + 0.5) as u8;
        Some(Color::rgba(channel(own.r), channel(own.g), channel(own.b), own.a))
    })
}

/// An SVG's colors as grays (`IconUtil.desaturate`'s `DesaturationFilter`).
pub fn desaturate(svg: &[u8]) -> Cow<'_, [u8]> {
    map_colors(svg, |own| {
        let gray = gray_of(own.r, own.g, own.b);
        Some(Color::rgba(gray, gray, gray, own.a))
    })
}

/// A color's gray: halfway between its strongest and its weakest channel.
pub fn gray_of(r: u8, g: u8, b: u8) -> u8 {
    ((u16::from(r.max(g).max(b)) + u16::from(r.min(g).min(b))) / 2) as u8
}

/// Replaces the hex colors of the `fill`, `stroke` and `stop-color` attributes with what `map`
/// returns for them; `None` keeps a color.
pub(crate) fn map_colors<'a>(svg: &'a [u8], map: impl Fn(Color) -> Option<Color>) -> Cow<'a, [u8]> {
    let Ok(text) = std::str::from_utf8(svg) else {
        return Cow::Borrowed(svg);
    };

    let mut out = String::with_capacity(text.len() + 32);
    let mut rest = text;
    let mut changed = false;
    while let Some((index, attribute, opacity)) = next_attribute(rest) {
        let value_start = index + attribute.len();
        let Some(value_len) = rest[value_start..].find('"') else { break };
        let value = &rest[value_start..value_start + value_len];
        out.push_str(&rest[..value_start]);

        let replacement = crate::stroke::parse(value).and_then(&map);
        match replacement {
            Some(to) => {
                changed = true;
                out.push('#');
                out.push_str(&to.to_hex(false));
                out.push('"');
                if to.a != 0xFF {
                    out.push_str(&format!(" {opacity}=\"{:.3}\"", to.a as f32 / 255.0));
                }
            }
            None => {
                out.push_str(value);
                out.push('"');
            }
        }
        rest = &rest[value_start + value_len + 1..];
    }

    if !changed {
        return Cow::Borrowed(svg);
    }
    out.push_str(rest);
    Cow::Owned(out.into_bytes())
}

/// The earliest color attribute in `text`, ignoring `*-opacity` lookalikes such as `fill-rule`.
fn next_attribute(text: &str) -> Option<(usize, &'static str, &'static str)> {
    ATTRIBUTES
        .iter()
        .filter_map(|&(attribute, opacity)| {
            let mut offset = 0;
            while let Some(found) = text[offset..].find(attribute) {
                let index = offset + found;
                let preceded_by_space = index == 0 || text.as_bytes()[index - 1].is_ascii_whitespace();
                if preceded_by_space {
                    return Some((index, attribute, opacity));
                }
                offset = index + attribute.len();
            }
            None
        })
        .min_by_key(|(index, _, _)| *index)
}

fn same_rgb(a: Color, b: Color) -> bool {
    a.r == b.r && a.g == b.g && a.b == b.b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_matching_colors_only() {
        let svg = br##"<svg fill="none"><path fill-rule="evenodd" fill="#ced0d6"/><path stroke="#CED0D6" fill="#43454A"/></svg>"##;
        let palette = [(Color::from_rgb(0xCED0D6), Color::from_rgb(0x112233))];
        let patched = patch_colors(svg, &palette);
        assert_eq!(
            std::str::from_utf8(&patched).unwrap(),
            r##"<svg fill="none"><path fill-rule="evenodd" fill="#112233"/><path stroke="#112233" fill="#43454A"/></svg>"##
        );
    }

    #[test]
    fn adds_opacity_for_translucent_colors() {
        let svg = br##"<svg><path fill="#CED0D6"/></svg>"##;
        let palette = [(Color::from_rgb(0xCED0D6), Color::rgba(0xFF, 0xFF, 0xFF, 0x80))];
        let patched = patch_colors(svg, &palette);
        assert!(std::str::from_utf8(&patched).unwrap().contains(r##"fill="#FFFFFF" fill-opacity="0.502""##));
    }

    #[test]
    fn borrows_when_unchanged() {
        let svg = br##"<svg><path fill="#000000"/></svg>"##;
        let palette = [(Color::from_rgb(0xCED0D6), Color::WHITE)];
        assert!(matches!(patch_colors(svg, &palette), Cow::Borrowed(_)));
    }
}
