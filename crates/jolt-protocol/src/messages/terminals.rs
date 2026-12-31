//! The requests about terminals.

use std::ops::Range;
use std::time::SystemTime;

use jolt_terminal::{CellSize, Colors, CursorLook, KeyEvent, MouseEvent, Query, Size, Update};
use prost::Message as _;

use super::{Said, Talk};
use crate::WorkerPath;
use crate::convert::{Field, Unknown};
use crate::wire;

/// Starts the user's shell. It keeps running until it exits or [`StopTerminal`], also without a connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartTerminal {
    /// The project that the terminal belongs to.
    pub project: WorkerPath,
    /// The working directory.
    pub folder: WorkerPath,
    pub size: TerminalSize,
    pub look: TerminalLook,
    /// The size limit of the scrollback.
    pub scrollback_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalStarted {
    /// The ID of the terminal.
    Started(String),
    /// The error message.
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListTerminals {
    /// `None` for all projects.
    pub project: Option<WorkerPath>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalInfo {
    pub id: String,
    pub project: WorkerPath,
    pub folder: WorkerPath,
    pub started_at: SystemTime,
    /// The name that the user gave it, or an empty one.
    pub name: String,
    pub runs_program: bool,
    /// Set by a program.
    pub title: String,
    /// The running command, or an empty one if the shell doesn't report it.
    pub command: String,
    /// How long it runs without a worker connected to it.
    pub limit_seconds: Option<u32>,
}

/// Subscribes to a terminal. The first output is a complete [`Update`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShowTerminal {
    pub id: String,
}

/// Closes the terminal and ends its programs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StopTerminal {
    pub id: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TerminalSize {
    pub screen: Size,
    pub cell: CellSize,
}

impl From<TerminalInput> for Said {
    fn from(input: TerminalInput) -> Self {
        Self::ToTerminal(input)
    }
}

impl Talk for ShowTerminal {
    type Said = TerminalInput;

    fn said(said: Said) -> Option<TerminalInput> {
        let Said::ToTerminal(input) = said else { return None };
        Some(input)
    }
}

/// From the worker to the process of a terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToTerminalProcess {
    /// Subscribes to the output.
    Show,
    /// Ends the shell and the process. The connection is closed once they have ended.
    Stop,
    Input(TerminalInput),
}

/// From the process of a terminal to the worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FromTerminalProcess {
    /// The first message of each connection.
    Info(TerminalInfo),
    Output(TerminalOutput),
}

/// Input for a terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalInput {
    Key(KeyEvent),
    Mouse(MouseEvent),
    Paste(String),
    /// Whether the terminal has the focus.
    Focus(bool),
    Resize(TerminalSize),
    Look(TerminalLook),
    /// Deletes the scrollback and the screen, except on the alternate screen.
    Clear,
    /// Requests lines of the scrollback.
    WantLines(Range<u64>),
    /// Searches the lines, and sends the matches with the updates. An empty text ends the search.
    Search(Query),
    /// Changes the name.
    Rename(String),
    /// Looks for paths of existing files in a line of the terminal, and sends [`TerminalOutput::Files`].
    FindFiles {
        line: u64,
        text: String,
    },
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
    /// The answer to [`TerminalInput::FindFiles`], in order.
    Files {
        line: u64,
        links: Vec<TerminalFileLink>,
    },
}

/// The path of a file or folder in a line of the terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalFileLink {
    /// In bytes, with the position.
    pub range: Range<usize>,
    pub path: WorkerPath,
    pub is_folder: bool,
    /// The line and the column after the path, counted from 1.
    pub position: Option<(u32, u32)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalClipboard {
    Standard,
    /// The primary selection on Linux.
    Primary,
}

/// For the connection to the process of a terminal, which has no other messages.
macro_rules! encoded {
    ($($own:ident = $wire:ident)*) => {$(
        impl $own {
            pub fn encoded(self) -> Vec<u8> {
                let wire: wire::$wire = self.into_wire();
                wire.encode_to_vec()
            }

            /// `None` if this version doesn't know the message.
            pub fn decoded(bytes: &[u8]) -> Option<Self> {
                let read = |wire: wire::$wire| -> Result<Self, Unknown> { Field::from_wire(wire) };
                read(wire::$wire::decode(bytes).ok()?).ok()
            }
        }
    )*};
}

encoded! {
    StartTerminal = StartTerminal
    TerminalStarted = StartTerminalAnswer
    ToTerminalProcess = ToTerminalProcess
    FromTerminalProcess = FromTerminalProcess
    TerminalInput = TerminalInput
    TerminalOutput = TerminalOutput
}
