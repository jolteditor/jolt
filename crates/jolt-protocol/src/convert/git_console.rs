//! Those of `proto/git_console.proto`.

use std::path::PathBuf;

use jolt_git::{ConsoleKind, ConsoleLine};

use super::{Field, NOT_KNOWN, Unknown, read};
use crate::messages::WatchGitConsole;
use crate::wire;

messages! {
    WatchGitConsole = WatchGitConsole { folder }
}

wrapped! {
    Vec<ConsoleLine> = WatchGitConsoleAnswer { lines }
}

choices! {
    ConsoleKind = GitConsoleKind in git_console_kind {
        System,
        Normal,
        Error,
        Terminal(color),
    }
}

impl Field<wire::GitConsoleLine> for ConsoleLine {
    fn into_wire(self) -> wire::GitConsoleLine {
        wire::GitConsoleLine { folder: self.folder.to_path_buf().into_wire(), parts: self.parts.into_wire() }
    }

    fn from_wire(wire: wire::GitConsoleLine) -> Result<Self, Unknown> {
        Ok(Self { folder: PathBuf::from_wire(wire.folder)?.into(), parts: read(wire.parts, "parts")? })
    }
}

impl Field<wire::GitConsoleText> for (ConsoleKind, String) {
    fn into_wire(self) -> wire::GitConsoleText {
        let (kind, text) = self;
        wire::GitConsoleText { kind: kind.into_wire(), text }
    }

    fn from_wire(wire: wire::GitConsoleText) -> Result<Self, Unknown> {
        Ok((read(wire.kind, "kind")?, wire.text))
    }
}

impl Field<u32> for u8 {
    fn into_wire(self) -> u32 {
        self.into()
    }

    fn from_wire(wire: u32) -> Result<Self, Unknown> {
        wire.try_into().map_err(|_| NOT_KNOWN)
    }
}
