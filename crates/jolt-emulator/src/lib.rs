//! Terminal emulator based on libghostty-vt. [`Emulator`] is a safe wrapper around the library, and [`Contents`] numbers its lines. The
//! library is not exposed outside this crate. See "Terminals and runs" in docs/remote.md.

mod bindings;
mod contents;
mod emulator;
mod marks;

pub use contents::Contents;
pub use emulator::{Clipboard, Emulator, Error, Event, Modes, Options, Place, Row, ScreenChange};
