//! The emulator of a terminal: it takes what programs write, and knows what is on the screen.
//!
//! The emulation is libghostty-vt's. Nothing outside this crate sees that.

mod bindings;
mod emulator;
mod grid;
mod input;

pub use emulator::{Clipboard, Colors, CursorLook, CursorShape, Emulator, Error, Event, Modes, Options, Progress, ScreenChange};
pub use grid::{Cell, CellSize, CellStyle, CellWidth, Color, Cursor, Place, Rgb, Row, Size, StyledText, Underline};
pub use input::{Key, KeyAction, KeyEvent, Modifiers, MouseAction, MouseButton, MouseEvent, MouseTracking};
