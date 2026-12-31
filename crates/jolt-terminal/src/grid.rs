// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/terminal/emulator/src/com/intellij/terminal/emulator/TerminalCursor.kt
// - plugins/terminal/emulator/src/com/intellij/terminal/emulator/TerminalGrid.kt

//! What is on the screen of a terminal and in its history.

use std::ops::Range;

/// In characters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub columns: u16,
    /// Those of the screen, without the history.
    pub rows: u16,
}

/// The size of a character in the pixels of the display. Zero if it isn't known, which programs then are told.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CellSize {
    pub width: u32,
    pub height: u32,
}

/// A row of the terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Screen(usize),
    /// The oldest is 0.
    History(usize),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cursor {
    pub column: usize,
    /// On the screen.
    pub row: usize,
    pub is_visible: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rgb(pub u8, pub u8, pub u8);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Color {
    /// The usual one for text or for the background.
    #[default]
    Default,
    /// One of the palette. The first 16 are the theme's.
    Palette(u8),
    Rgb(Rgb),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Underline {
    #[default]
    None,
    Single,
    Double,
    Curly,
    Dotted,
    Dashed,
}

/// IntelliJ leaves out the lines through and over the text, and the colour of underlines.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct CellStyle {
    pub foreground: Color,
    pub background: Color,
    pub underline_color: Color,
    pub underline: Underline,
    pub bold: bool,
    pub faint: bool,
    pub italic: bool,
    pub blink: bool,
    pub inverse: bool,
    pub hidden: bool,
    pub strikethrough: bool,
    pub overline: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CellWidth {
    #[default]
    Narrow,
    /// The first of the two cells of a wide character.
    Wide,
    /// The second, which has nothing.
    Spacer,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cell {
    /// A character with its accents and the like. Empty if nothing was written there.
    pub text: String,
    pub width: CellWidth,
    pub style: CellStyle,
    /// The address of a link that the program has made (OSC 8).
    pub link: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    pub cells: Vec<Cell>,
    /// Whether the line goes on in the next row, as it was too long for this one.
    pub is_wrapped: bool,
}

/// Text with its styles and links. What has no range has the default style and no link. The ranges are in bytes, ascending, and as long as
/// possible.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StyledText {
    pub text: String,
    pub styles: Vec<(Range<usize>, CellStyle)>,
    pub links: Vec<(Range<usize>, String)>,
}

impl Row {
    /// The text without the empty cells at the end. Those with a style count, as spaces, and so do spaces that were written.
    pub fn styled_text(&self) -> StyledText {
        let mut line = StyledText::default();
        let mut written = 0;
        for cell in self.cells.iter().filter(|cell| cell.width != CellWidth::Spacer) {
            let start = line.text.len();
            line.text.push_str(cell.shown());
            let range = start..line.text.len();
            let is_styled = cell.style != CellStyle::default();
            if is_styled {
                extend(&mut line.styles, range.clone(), &cell.style);
            }
            if let Some(link) = &cell.link {
                extend(&mut line.links, range.clone(), link);
            }
            if is_styled || !cell.text.is_empty() {
                written = range.end;
            }
        }
        line.text.truncate(written);
        // A link on empty cells.
        line.links.retain_mut(|(range, _)| {
            range.end = range.end.min(written);
            range.start < range.end
        });
        line
    }

    /// Where the text of a column begins, in bytes.
    pub fn offset_of(&self, column: usize) -> usize {
        let before = self.cells.iter().take(column).filter(|cell| cell.width != CellWidth::Spacer);
        before.map(|cell| cell.shown().len()).sum()
    }
}

impl Cell {
    fn shown(&self) -> &str {
        if self.text.is_empty() { " " } else { &self.text }
    }
}

/// Adds a range, or makes the last one longer if it touches and says the same.
pub(crate) fn extend<T: PartialEq + Clone>(ranges: &mut Vec<(Range<usize>, T)>, range: Range<usize>, value: &T) {
    match ranges.last_mut() {
        Some((last, same)) if last.end == range.start && same == value => last.end = range.end,
        _ => ranges.push((range, value.clone())),
    }
}
