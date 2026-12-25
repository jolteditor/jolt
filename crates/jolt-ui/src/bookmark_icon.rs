// Copyright 2000-2022 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/lang-api/src/com/intellij/ide/bookmark/BookmarkType.kt.

//! A bookmark's icon: a plain one, or its mnemonic on a card (`BookmarkIcon`).

use gpui::{App, IntoElement, ParentElement, RenderOnce, Styled, Window, canvas, div, point, px};

use crate::theme::ActiveTheme;

/// `IconSize`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BookmarkIconSize {
    Gutter,
    Regular,
}

impl BookmarkIconSize {
    /// The icon's side: `BookmarkIcon.createBookmarkIcon`'s `paintSize`.
    pub const fn side(self) -> f32 {
        match self {
            Self::Gutter => 14.,
            Self::Regular => 16.,
        }
    }
}

/// The icon of a bookmark with the mnemonic `sign`, or of one without.
pub fn path(sign: Option<char>, size: BookmarkIconSize) -> &'static str {
    match (sign, size) {
        (None, BookmarkIconSize::Gutter) => "expui/gutter/bookmark.svg",
        (None, BookmarkIconSize::Regular) => "expui/bookmarks/bookmark.svg",
        (Some(_), BookmarkIconSize::Gutter) => "expui/gutter/mnemonic.svg",
        (Some(_), BookmarkIconSize::Regular) => "expui/bookmarks/mnemonic.svg",
    }
}

#[derive(IntoElement, Clone)]
pub struct BookmarkIcon {
    sign: Option<char>,
    size: BookmarkIconSize,
    side: f32,
    desaturated: bool,
}

impl BookmarkIcon {
    pub fn new(sign: Option<char>, size: BookmarkIconSize) -> Self {
        Self { sign, size, side: size.side(), desaturated: false }
    }

    /// Scaled to `side`, as an editor with a larger font does.
    pub fn scaled(self, side: f32) -> Self {
        Self { side, ..self }
    }

    /// In grays, for a bookmark that is no longer valid (`IconUtil.desaturate`).
    pub fn desaturated(self, desaturated: bool) -> Self {
        Self { desaturated, ..self }
    }
}

/// `MnemonicPainter.paint`: how high the mnemonic's font is for the icon's height.
const SIGN_HEIGHT: f32 = 0.75;

impl RenderOnce for BookmarkIcon {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let icon = crate::icon(path(self.sign, self.size)).desaturated(self.desaturated);
        let Some(sign) = self.sign else { return div().flex_none().size(px(self.side)).child(icon.size(px(self.side))) };
        let theme = cx.theme();
        // `EditorColorsUtil.getColor(null, MNEMONIC_ICON_FOREGROUND)`: the theme's color, not the scheme's.
        let default = if theme.is_dark() { 0xBBBBBB } else { 0x000000 };
        let mut color = theme.color_or("Bookmark.Mnemonic.iconForeground", default);
        if self.desaturated {
            let channel = |value: f32| (value * 255.).round() as u8;
            let rgba = gpui::Rgba::from(color);
            let gray = f32::from(jolt_icons::gray_of(channel(rgba.r), channel(rgba.g), channel(rgba.b))) / 255.;
            color = gpui::Rgba { r: gray, g: gray, b: gray, a: rgba.a }.into();
        }
        // `EditorFontType.PLAIN.globalFont`.
        let font = theme.editor_font();
        let side = self.side;
        let sign = canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                let size = px(SIGN_HEIGHT * side);
                let text_system = window.text_system().clone();
                let id = text_system.resolve_font(&font);
                let Ok(ink) = text_system.typographic_bounds(id, size, sign) else { return };
                // The middle of the glyph's ink at the icon's middle: its box goes up from the baseline.
                let x = bounds.origin.x - ink.origin.x + (px(side) - ink.size.width) * 0.5;
                let baseline = bounds.origin.y + ink.origin.y + ink.size.height + (px(side) - ink.size.height) * 0.5;
                let run = gpui::TextRun {
                    len: sign.len_utf8(),
                    font: font.clone(),
                    color,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let line = text_system.shape_line(sign.to_string().into(), size, &[run], None);
                let height = line.ascent + line.descent;
                line.paint(point(x, baseline - line.ascent), height, gpui::TextAlign::Left, None, window, cx).ok();
            },
        );
        div().flex_none().relative().size(px(side)).child(icon.size(px(side))).child(sign.absolute().top_0().left_0().size_full())
    }
}
