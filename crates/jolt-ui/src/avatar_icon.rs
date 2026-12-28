// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/util/ui/src/com/intellij/util/ui/AvatarUtils.kt.

//! The icon of a project or a user: the initials of the name on a square with a gradient.

use std::fmt::Write as _;

use gpui::{App, FontWeight, Hsla, ImageSource, IntoElement, RenderOnce, SharedString, Styled as _, Window, div, img, px};

use crate::ActiveTheme as _;

/// `AvatarIcon`, drawn into an image: what fades it, such as an inactive window, fades it as a whole.
#[derive(IntoElement)]
pub struct AvatarIcon {
    name: SharedString,
    colors: (Hsla, Hsla),
    size: i32,
    arc_ratio: f32,
}

impl AvatarIcon {
    /// For `name`, with the colors of the top right corner and the bottom left one.
    pub fn new(name: impl Into<SharedString>, colors: (Hsla, Hsla), size: i32) -> Self {
        Self { name: name.into(), colors, size, arc_ratio: 0. }
    }

    /// How large the corners' arcs are, 1 being as large as the icon.
    pub fn arc_ratio(mut self, ratio: f32) -> Self {
        self.arc_ratio = ratio;
        self
    }

    /// `AvatarUtils.generateColoredAvatar`, in the pixels of a screen with `scale`.
    fn document(&self, scale: f32, window: &Window, cx: &App) -> String {
        // `getNewUiFont`: JetBrains Mono at 13/20 of the size. It asks for `WEIGHT_DEMIBOLD`, but a Java `Font` is bold only from
        // `WEIGHT_BOLD`, so the regular face draws it.
        let family = &cx.theme().editor_font_family;
        let font_size = px((13 * self.size / 20) as f32);
        // `applyQualityRenderingHints`: fractional metrics.
        let font = gpui::Font { weight: FontWeight::NORMAL, ..crate::fonts::fractional_ui_font(family) };
        let metrics = crate::FontMetrics::new(family, font_size, FontWeight::NORMAL, cx);
        let text = initials(&self.name);
        // `UIUtil.drawCenteredString`: the width less a pixel centered, the baseline two fifths of the ascent below the middle, each
        // halved as an integer.
        let width = f32::from(crate::text_metrics::fractional_string_width(&text, &font, font_size, window)) as i32 - 1;
        let x = ((self.size - width) / 2).max(0) as f32 * scale;
        let baseline = (self.size / 2 + metrics.ascent * 2 / 5).max(0) as f32 * scale;
        let size = self.size as f32 * scale;
        let radius = size * self.arc_ratio / 2.;
        let [start, end] = [self.colors.0, self.colors.1].map(|color| crate::java2d::svg_color(color).0);
        let mut svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}">"#);
        write!(
            svg,
            r#"<linearGradient id="g" gradientUnits="userSpaceOnUse" x1="0" y1="{size}" x2="{size}" y2="0"><stop stop-color="{end}"/><stop offset="1" stop-color="{start}"/></linearGradient><rect width="{size}" height="{size}" rx="{radius}" fill="url(#g)"/>"#
        )
        .ok();
        // Only letters and digits, so nothing in it has to be escaped.
        let (family, font_size) = (family.replace('"', "'"), f32::from(font_size) * scale);
        write!(svg, r##"<text x="{x}" y="{baseline}" font-family="{family}" font-size="{font_size}" fill="#FFFFFF">{text}</text></svg>"##)
            .ok();
        svg
    }
}

impl RenderOnce for AvatarIcon {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scale = window.scale_factor();
        let document = self.document(scale, window, cx);
        let pixels = (self.size as f32 * scale).round() as i32;
        let size = px(self.size as f32);
        match crate::java2d::rasterize(document, pixels, pixels, cx) {
            Some(image) => img(ImageSource::Render(image)).size(size).flex_none().into_any_element(),
            None => div().size(size).flex_none().into_any_element(),
        }
    }
}

/// `AvatarUtils.initials`: two camel-case initials (`MyProject` is `MP`), else the first
/// letters of the first and last words split on spaces, commas, dashes, underscores or dots
/// (`intellij-community` is `IC`), else the single initial (`jolt` is `J`).
fn initials(text: &str) -> String {
    let filtered = text.trim();
    let camel_case = from_camel_case(text);
    if camel_case.chars().count() == 2 {
        return camel_case;
    }
    let delimiters: [&[char]; 6] = [&[' '], &[','], &['-'], &['_'], &['.'], &['`', '\'', '"']];
    let words = delimiters.iter().find_map(|delimiters| split_at_least_two_non_empty(filtered, delimiters));
    match words {
        Some(words) => {
            let first = words.first().and_then(|w| w.chars().next());
            let last = words.last().and_then(|w| w.chars().next());
            first.into_iter().chain(last).collect::<String>().to_uppercase()
        }
        None => camel_case,
    }
}

fn split_at_least_two_non_empty(text: &str, delimiters: &[char]) -> Option<Vec<String>> {
    let words: Vec<String> = text
        .split(delimiters)
        .map(|word| word.chars().filter(|c| c.is_alphanumeric()).collect::<String>())
        .filter(|word| !word.is_empty())
        .collect();
    (words.len() >= 2).then_some(words)
}

/// `generateFromCamelCase`: from the first letter, the run of letters and digits, keeping the
/// first character and the upper-case ones, at most two.
fn from_camel_case(text: &str) -> String {
    text.chars()
        .skip_while(|c| !c.is_alphabetic())
        .take_while(|c| c.is_alphanumeric())
        .enumerate()
        .filter(|(index, c)| *index == 0 || c.is_uppercase())
        .map(|(_, c)| c)
        .take(2)
        .collect::<String>()
        .to_uppercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initials_follow_avatar_utils() {
        assert_eq!(initials("jolt"), "J");
        assert_eq!(initials("MyProject"), "MP");
        assert_eq!(initials("intellij-community"), "IC");
        assert_eq!(initials("John-Smith-Harris"), "JH");
        assert_eq!(initials("My-Project"), "MP");
    }
}
