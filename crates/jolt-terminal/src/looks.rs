// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/terminal/emulator/src/com/intellij/terminal/emulator/TerminalCursor.kt
// - plugins/terminal/emulator/src/com/intellij/terminal/emulator/TerminalGrid.kt
// - plugins/terminal/emulator/src/com/intellij/terminal/emulator/TerminalProgress.kt

//! Sizes, colours, styles and the cursor.

/// The terminal size in character cells.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Size {
    pub columns: u16,
    /// Rows of the screen, without the scrollback.
    pub rows: u16,
}

/// The size of a character cell in device pixels, or 0 if unknown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CellSize {
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cursor {
    pub column: u16,
    /// Relative to the top of the screen.
    pub row: u16,
    pub is_visible: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rgb(pub u8, pub u8, pub u8);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Color {
    /// The default foreground or background color.
    #[default]
    Default,
    /// An index into the 256-color palette. The first 16 colors come from the theme.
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

/// Text attributes. `strikethrough`, `overline` and `underline_color` are not in IntelliJ's `CellStyle`.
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Colors {
    pub foreground: Rgb,
    pub background: Rgb,
    /// The first 16 colors of the palette.
    pub ansi: [Rgb; 16],
    pub is_dark: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CursorShape {
    #[default]
    Block,
    Underline,
    Bar,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CursorLook {
    pub shape: CursorShape,
    pub blinks: bool,
}

/// Progress reported by the program (OSC 9;4), with an optional percentage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    Normal(Option<u8>),
    Error(Option<u8>),
    Paused(Option<u8>),
    Indeterminate,
}
