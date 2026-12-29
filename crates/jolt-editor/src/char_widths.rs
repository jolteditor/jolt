// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/view/TextFonts.kt
// - platform/platform-impl/src/com/intellij/openapi/editor/ex/util/EditorUtil.java

//! How wide characters are, each by itself, for what needs a line's width without laying it out: where lines wrap, and where
//! popups go.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{App, Font, Pixels, SharedString, TextRun, TextSystem, WindowTextSystem};

use crate::gutter::string_width;
use crate::metrics::EditorMetrics;
use crate::special_characters;
use jolt_ui::advanced_settings::SHOW_SPECIAL_CHARACTERS;

/// The characters that all fonts of an editor have (`isPrintableAscii`).
const PRINTABLE_ASCII: std::ops::RangeInclusive<char> = ' '..='~';

/// For how many fonts and sizes the widths are kept.
const KEPT: usize = 8;

/// The widths of the characters in a font of some size.
pub(crate) struct CharWidths {
    fonts: Arc<TextSystem>,
    font: Font,
    size: Pixels,
    letter_spacing: f32,
    /// Whether special characters are shown by their codes.
    with_codes: bool,
    ascii: Vec<f32>,
    others: RefCell<HashMap<char, f32>>,
}

impl PartialEq for CharWidths {
    fn eq(&self, other: &Self) -> bool {
        self.is_of(&other.fonts, &other.font, other.size, other.letter_spacing, other.with_codes)
    }
}

impl CharWidths {
    /// Those of an editor's font. Editors with the same one share them.
    pub fn of(font: &Font, size: Pixels, metrics: &EditorMetrics, cx: &App) -> Rc<Self> {
        thread_local! {
            static SHARED: RefCell<Vec<Rc<CharWidths>>> = const { RefCell::new(Vec::new()) };
        }
        let fonts = cx.text_system();
        SHARED.with_borrow_mut(|shared| {
            if let Some(known) =
                shared.iter().find(|widths| widths.is_of(fonts, font, size, metrics.letter_spacing, SHOW_SPECIAL_CHARACTERS.is_on()))
            {
                return known.clone();
            }
            let id = fonts.resolve_font(font);
            let ascii = PRINTABLE_ASCII.map(|c| match fonts.advance(id, size, c) {
                Ok(advance) => f32::from(advance.width) + metrics.letter_spacing,
                Err(_) => metrics.space_width,
            });
            let widths = Rc::new(Self {
                fonts: fonts.clone(),
                font: font.clone(),
                size,
                letter_spacing: metrics.letter_spacing,
                with_codes: SHOW_SPECIAL_CHARACTERS.is_on(),
                ascii: ascii.collect(),
                others: RefCell::default(),
            });
            if shared.len() == KEPT {
                shared.remove(0);
            }
            shared.push(widths.clone());
            widths
        })
    }

    fn is_of(&self, fonts: &Arc<TextSystem>, font: &Font, size: Pixels, letter_spacing: f32, with_codes: bool) -> bool {
        let is_of_font = Arc::ptr_eq(&self.fonts, fonts) && self.font == *font && self.size == size;
        is_of_font && self.letter_spacing == letter_spacing && self.with_codes == with_codes
    }

    /// The width of a character other than a tab (`codePointWidth`). It isn't minded that some with a code are shown as they are
    /// between certain others.
    pub fn width(&self, character: char) -> f32 {
        if PRINTABLE_ASCII.contains(&character) {
            return self.ascii[character as usize - *PRINTABLE_ASCII.start() as usize];
        }
        *self.others.borrow_mut().entry(character).or_insert_with(|| {
            match special_characters::code(character).filter(|_| self.with_codes) {
                Some(code) => string_width(code.chars().map(|c| self.ascii[c as usize - ' ' as usize] - self.letter_spacing).sum()),
                None => self.shaped_width(character) + self.letter_spacing,
            }
        })
    }

    /// In the font that has it, if this one doesn't.
    fn shaped_width(&self, character: char) -> f32 {
        let text = SharedString::from(character.to_string());
        let run = TextRun { len: text.len(), font: self.font.clone(), ..TextRun::default() };
        f32::from(WindowTextSystem::new(self.fonts.clone()).shape_line(text, self.size, &[run], None).width)
    }
}

/// Where a tab at `x` ends (`EditorUtil.nextTabStop`).
pub(crate) fn next_tab_stop(x: f32, space_width: f32, tab_width: f32) -> f32 {
    (((x + space_width / 2.) / tab_width).trunc() + 1.) * tab_width
}
