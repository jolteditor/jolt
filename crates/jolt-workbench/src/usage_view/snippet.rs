// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/usageView/src/com/intellij/usages/TextChunk.java.

//! A usage's text as the lists of usages show it, in the colors of its highlighting.

use gpui::{App, Hsla};
pub(crate) use jolt_text::snippet::*;
use jolt_ui::ActiveTheme as _;
use jolt_ui::colored_text::Fragment;

/// The parts of a usage's text in their colors, and whether each is in the usage; all in `forced`
/// if given, as a selected row's are. Only the colors are the highlighting's
/// (`TextChunk.getSimpleAttributesIgnoreBackground`, `originalAttrs.setFontType(Font.PLAIN)`).
pub(crate) fn fragments<'a>(snippet: &'a [Chunk], forced: Option<Hsla>, cx: &'a App) -> impl Iterator<Item = (Fragment, bool)> + 'a {
    // `UsageTreeColorsScheme`.
    let scheme = cx.theme().popup_scheme();
    let plain = jolt_ui::hsla(scheme.default_foreground());
    snippet.iter().map(move |chunk| {
        let color = forced.unwrap_or_else(|| {
            let attributes = chunk.keys.iter().find_map(|key| scheme.attributes(key));
            attributes.and_then(|attributes| attributes.foreground).map_or(plain, jolt_ui::hsla)
        });
        (Fragment::new(chunk.text.clone(), color), chunk.matched)
    })
}
