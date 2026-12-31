//! Input and output of terminals.

use std::ops::Range;

use jolt_terminal::{CellSize, Colors, CursorLook, KeyEvent, MouseEvent, Size, Update};
use prost::Message as _;

use crate::convert::{Field, Unknown};
use crate::wire;

/// Input for a terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalInput {
    Key(KeyEvent),
    Mouse(MouseEvent),
    Paste(String),
    /// Whether the terminal has the focus.
    Focus(bool),
    Resize {
        size: Size,
        cell: CellSize,
    },
    Look(TerminalLook),
    /// Requests lines of the scrollback.
    WantLines(Range<u64>),
    /// The last [`TerminalOutput::Update`] was processed. The next one is only sent after this.
    Updated,
}

/// Colors and cursor of the client, for programs that query them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalLook {
    pub colors: Colors,
    pub cursor: CursorLook,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalOutput {
    Update(Box<Update>),
    Bell,
    /// The program sets the clipboard, or clears it if there is no text.
    Copy {
        clipboard: TerminalClipboard,
        text: Option<String>,
    },
    /// The shell has exited, with its exit code if it has one. This is the last message.
    Exited(Option<i32>),
    /// There is no such terminal. This is the last message.
    Missing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalClipboard {
    Standard,
    /// The primary selection on Linux.
    Primary,
}

/// For the connection to the process of a terminal, which has no other messages.
macro_rules! encoded {
    ($($own:ident)*) => {$(
        impl $own {
            pub fn encoded(self) -> Vec<u8> {
                let wire: wire::$own = self.into_wire();
                wire.encode_to_vec()
            }

            /// `None` if this version doesn't know the message.
            pub fn decoded(bytes: &[u8]) -> Option<Self> {
                let read = |wire: wire::$own| -> Result<Self, Unknown> { Field::from_wire(wire) };
                read(wire::$own::decode(bytes).ok()?).ok()
            }
        }
    )*};
}

encoded!(TerminalInput TerminalOutput);
