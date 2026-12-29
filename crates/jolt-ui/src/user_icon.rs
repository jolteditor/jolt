// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/ide/ui/customization/CustomActionsSchema.kt (loadCustomIcon).

//! Icons from the user's own SVG and PNG files, which [`crate::icon`] draws for an absolute path.

use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

/// The size icons show at; a larger picture is made to fit, and a smaller one keeps its size in the middle.
const SIZE: f32 = 16.;

/// What ends the names of an icon's variants for dark themes and for sharp screens.
const VARIANTS: [&str; 4] = ["@2x_dark", "_dark@2x", "_dark", "@2x"];

/// Why a file is no icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// There is none, or nothing to see in it.
    NotFound,
    Format,
}

/// Whether the file at `path` is an icon.
pub fn check(path: &str) -> Result<(), Fault> {
    read(Path::new(path)).map(drop)
}

/// The SVG that draws the file at `path`, or the variant beside it for the theme and the screen, whichever of them was chosen.
pub(crate) fn svg(path: &str, dark: bool, sharp: bool) -> Option<Vec<u8>> {
    let (name, extension) = path.rsplit_once('.').unwrap_or((path, "svg"));
    let plain = VARIANTS.iter().find_map(|variant| name.strip_suffix(variant)).unwrap_or(name);
    let wanted = match (dark, sharp) {
        (true, true) => &["@2x_dark", "_dark@2x", "_dark", "@2x", ""][..],
        (true, false) => &["_dark", ""],
        (false, true) => &["@2x", ""],
        (false, false) => &[""],
    };
    let variants = wanted.iter().map(|variant| format!("{plain}{variant}.{extension}"));
    // Without the plain one the chosen file itself is the icon.
    variants.chain([path.to_owned()]).find_map(|path| read(Path::new(&path)).ok())
}

fn read(path: &Path) -> Result<Vec<u8>, Fault> {
    let bytes = std::fs::read(path).map_err(|_| Fault::NotFound)?;
    let (size, link) = match image::load_from_memory_with_format(&bytes, image::ImageFormat::Png) {
        Ok(image) => ((image.width() as f32, image.height() as f32), "image/png"),
        Err(_) => (svg_size(&bytes).ok_or(Fault::Format)?, "image/svg+xml"),
    };
    let (width, height) = size;
    if width <= 1. || height <= 1. {
        return Err(Fault::NotFound);
    }
    let scale = (SIZE / width.max(height)).min(1.);
    let (width, height) = (width * scale, height * scale);
    let (x, y) = ((SIZE - width) / 2., (SIZE - height) / 2.);
    let data = STANDARD.encode(&bytes);
    let drawn = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{SIZE}" height="{SIZE}"><image x="{x}" y="{y}" width="{width}" height="{height}" href="data:{link};base64,{data}"/></svg>"#
    );
    Ok(drawn.into_bytes())
}

/// The size an SVG says it has, or its view box's.
fn svg_size(bytes: &[u8]) -> Option<(f32, f32)> {
    let text = std::str::from_utf8(bytes).ok()?;
    let options = roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
    let document = roxmltree::Document::parse_with_options(text, options).ok()?;
    let root = document.root_element();
    if root.tag_name().name() != "svg" {
        return None;
    }
    let side = |name: &str| root.attribute(name)?.trim_end_matches("px").parse::<f32>().ok();
    let view: Vec<f32> = root.attribute("viewBox").unwrap_or_default().split([' ', ',']).filter_map(|side| side.parse().ok()).collect();
    let of_view = |index: usize| view.get(index).copied();
    Some((side("width").or(of_view(2)).unwrap_or(SIZE), side("height").or(of_view(3)).unwrap_or(SIZE)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> std::path::PathBuf {
        let folder = std::env::temp_dir().join(format!("jolt-user-icon-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("a folder");
        folder
    }

    #[test]
    fn a_large_picture_fits_and_a_small_one_is_in_the_middle() {
        let folder = folder("sizes");
        let file = |name: &str, width: u32, height: u32| {
            let path = folder.join(name);
            image::RgbaImage::from_pixel(width, height, image::Rgba([255, 0, 0, 255])).save(&path).expect("saved");
            String::from_utf8(read(&path).expect("an icon")).expect("text")
        };
        assert!(file("large.png", 64, 32).contains(r#"x="0" y="4" width="16" height="8""#));
        assert!(file("small.png", 10, 10).contains(r#"x="3" y="3" width="10" height="10""#));
        std::fs::remove_dir_all(folder).expect("removed");
    }

    #[test]
    fn the_variant_for_the_theme_is_used() {
        let folder = folder("variants");
        let write = |name: &str, color: &str| {
            let text = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><path fill="{color}"/></svg>"#);
            std::fs::write(folder.join(name), text).expect("written");
        };
        write("mine.svg", "black");
        write("mine_dark.svg", "white");
        write("alone_dark.svg", "gray");
        let shown = |name: &str, dark: bool| {
            let path = folder.join(name);
            let drawn = String::from_utf8(svg(path.to_str().expect("text"), dark, true).expect("an icon")).expect("text");
            let data = drawn.split("base64,").nth(1).and_then(|data| data.split('"').next()).expect("data");
            let own = String::from_utf8(STANDARD.decode(data).expect("decoded")).expect("text");
            own.split('"').nth(7).expect("a color").to_owned()
        };
        assert_eq!([shown("mine.svg", false), shown("mine.svg", true), shown("mine_dark.svg", false)], ["black", "white", "black"]);
        assert_eq!(shown("alone_dark.svg", false), "gray");
        std::fs::write(folder.join("text.svg"), "no picture").expect("written");
        let checked = |name: &str| check(folder.join(name).to_str().expect("text"));
        assert_eq!([checked("mine.svg"), checked("none.svg"), checked("text.svg")], [Ok(()), Err(Fault::NotFound), Err(Fault::Format)]);
        std::fs::remove_dir_all(folder).expect("removed");
    }
}
