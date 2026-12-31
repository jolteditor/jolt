//! Terminal types shared by the client and the worker: lines, styles, key and mouse events, screen updates. The emulator is in
//! `jolt-emulator`. See "Terminals and runs" in docs/remote.md.

mod input;
mod line;
mod looks;
mod updates;

pub use input::{Key, KeyAction, KeyEvent, Modifiers, MouseAction, MouseButton, MouseEvent, MouseTracking};
pub use line::{CellRun, Line};
pub use looks::{CellSize, CellStyle, Color, Colors, Cursor, CursorLook, CursorShape, Progress, Rgb, Size, Underline};
pub use updates::{Change, Extent, Moved, Screen, Shown, State, Unfit, Update, Viewer};
