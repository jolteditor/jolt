// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/openapi/editor/impl/view/SpecialCharacterFragment.java.

//! Characters that can't be seen, such as control codes and spaces of other widths, which are shown by their names in brackets.

use std::sync::LazyLock;

use gpui::{Bounds, Hsla, Pixels, Point, Window, fill, point, px, size};
pub(crate) use jolt_text::special_characters::code;
use jolt_ui::advanced_settings::SHOW_SPECIAL_CHARACTERS;
use regex::Regex;

use crate::metrics::EditorMetrics;

const BRACKETS_DISTANCE_TO_TEXT: i32 = 4;
const BRACKETS_SIZE: f32 = 2.;
const BRACKETS_THICKNESS: f32 = 1.;

/// How many characters the longest code has.
pub(crate) const LONGEST_CODE: usize = 6;

/// What is shown for a character between two others, unless it changes how those look.
pub(crate) fn shown_as(character: char, before: Option<char>, after: Option<char>) -> Option<&'static str> {
    static MARK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\p{Mn}").unwrap());
    static FORMAT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\p{Cf}").unwrap());
    let code = code(character).filter(|_| SHOW_SPECIAL_CHARACTERS.is_on())?;
    let is = |of: &Regex, character: char| of.is_match(character.encode_utf8(&mut [0; 4]));
    let is_kept = match character {
        // A combining mark is shown by itself after a space.
        '\u{a0}' | '\u{2000}'..='\u{200a}' | '\u{202f}' | '\u{205f}' => after.is_some_and(|after| is(&MARK, after)),
        // They join and part letters and emoji (`hideJoiningCharactersAround`).
        '\u{200c}' | '\u{200d}' => [before, after].into_iter().flatten().any(|beside| !beside.is_ascii() && !is(&FORMAT, beside)),
        _ => false,
    };
    (!is_kept).then_some(code)
}

/// The brackets above and below a code, by how far they are from the text's baseline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Brackets {
    above: i32,
    below: i32,
}

impl Brackets {
    pub fn new(metrics: &EditorMetrics) -> Self {
        Self {
            above: metrics.ascent.min(metrics.cap_height + BRACKETS_DISTANCE_TO_TEXT),
            below: metrics.descent.min(BRACKETS_DISTANCE_TO_TEXT) - 1,
        }
    }

    /// `drawBrackets`, around a code at `origin` on the baseline.
    pub fn paint(self, origin: Point<Pixels>, width: Pixels, color: Hsla, window: &mut Window) {
        // `LinePainter2D`: a line starts at a whole pixel of the screen, and ends with the one after its last point.
        let device = window.scale_factor();
        let whole = |x: Pixels| px((f32::from(x) * device).round() / device);
        let filled = |x: Pixels| px(jolt_ui::java2d::filled_edge(f32::from(x) * device) / device);
        let (left, right) = (whole(origin.x), whole(origin.x + width - px(1.)));
        let thickness = px(BRACKETS_THICKNESS);
        let side = px(BRACKETS_SIZE + 1.);
        let (top, bottom) = (origin.y - px(self.above as f32), origin.y + px(self.below as f32));
        let mut line = |x, y, width, height| window.paint_quad(fill(Bounds::new(point(x, y), size(width, height)), color));
        for (y, sides) in [(top, top), (bottom, bottom + thickness - side)] {
            line(left, y, filled(origin.x + width) - left, thickness);
            line(left, sides, thickness, side);
            line(right, sides, thickness, side);
        }
    }
}

#[cfg(test)]
mod tests {
    use jolt_text::special_characters::columns;

    use super::*;

    #[test]
    fn characters_that_have_codes() {
        let codes = |text: &str| text.chars().map(|c| code(c).unwrap_or("-")).collect::<Vec<_>>().join(" ");
        assert_eq!(codes("\0\u{8}\t\n\u{b}\u{c}\r\u{e}\u{1f} ~\u{7f}"), "NUL BS - - VT FF - SO US - - DEL");
        assert_eq!(codes("\u{80}\u{81}\u{85}\u{99}\u{9f}\u{a0}\u{a1}\u{ad}é"), "- HOP NEL SGCI APC NBSP - SHY -");
        assert_eq!(codes("\u{2000}\u{2004}\u{200b}\u{200f}\u{2010}"), "NQSP 3/MSP ZWSP RLM -");
        assert_eq!(codes("\u{2028}\u{202f}\u{205f}\u{2060}\u{2064}\u{2065}\u{206f}"), "LSEP NNBSP MMSP WJ + - NODS");
        assert_eq!(codes("\u{34f}\u{61c}\u{feff}\u{3000}"), "CGJ ALM ZWNBSP -");
        assert_eq!(('\0'..='\u{ffff}').map(columns).max(), Some(LONGEST_CODE));
    }

    #[test]
    fn codes_can_be_left_out() {
        jolt_ui::advanced_settings::load([("editor.show.special.chars", "false")]);
        assert_eq!(shown_as('\u{a0}', Some('a'), Some('b')), None);
        assert_eq!(shown_as('\0', None, None), None);
        jolt_ui::advanced_settings::load([]);
    }

    #[test]
    fn characters_that_change_others_stay() {
        assert_eq!(shown_as('\u{a0}', Some('a'), Some('b')), Some("NBSP"));
        assert_eq!(shown_as('\u{a0}', Some('a'), Some('\u{301}')), None);
        assert_eq!(shown_as('\u{2003}', None, None), Some("EMSP"));
        // A zero width space isn't one of those with a width.
        assert_eq!(shown_as('\u{200b}', None, Some('\u{301}')), Some("ZWSP"));
        assert_eq!(shown_as('\u{200d}', Some('a'), Some('b')), Some("ZWJ"));
        assert_eq!(shown_as('\u{200d}', Some('👩'), Some('💻')), None);
        assert_eq!(shown_as('\u{200c}', Some('a'), Some('ی')), None);
        assert_eq!(shown_as('\u{200d}', Some('\u{200c}'), None), Some("ZWJ"));
    }
}
