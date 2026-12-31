//! Terminal types shared by the client and the worker: lines, styles, key and mouse events, screen updates. The emulator is in
//! `jolt-emulator`. See "Terminals and runs" in docs/remote.md.

mod blocks;
mod input;
mod line;
mod looks;
mod predictions;
mod search;
mod updates;

pub use blocks::{Block, Blocks, NewBlocks, Position};
pub use input::{Key, KeyAction, KeyEvent, Modifiers, MouseAction, MouseButton, MouseEvent, MouseTracking};
pub use line::{CellRun, Line};
pub use looks::{CellSize, CellStyle, Color, Colors, Cursor, CursorLook, CursorShape, Progress, Rgb, Size, Underline};
pub use predictions::Typed;
pub use search::{Found, FoundPart, MATCHES_LIMIT, Match, Matches, Query};
pub use updates::{Change, Extent, Moved, Screen, Shown, State, Unfit, Update, Viewer};
