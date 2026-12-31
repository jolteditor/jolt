//! Paths in messages.

use crate::convert::{self, Field, Unknown};
use crate::wire;

pub use jolt_util::machine_path::{Machine, MachinePath, WorkerPath};

impl Field<wire::Path> for WorkerPath {
    fn into_wire(self) -> wire::Path {
        let system = if self.is_of_windows() { wire::System::Windows } else { wire::System::Unix };
        wire::Path { system: system.into(), text: self.into_bytes() }
    }

    fn from_wire(path: wire::Path) -> Result<Self, Unknown> {
        if path.text.is_empty() {
            return Err(Unknown("path"));
        }
        match path.system() {
            wire::System::Unspecified => Err(Unknown("system")),
            wire::System::Unix => Ok(Self::of_unix(path.text)),
            wire::System::Windows => Ok(Self::of_windows(path.text)),
        }
    }
}

convert::required!(WorkerPath = Path);

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn names_need_not_be_unicode() {
        use std::os::unix::ffi::OsStrExt;
        use std::path::Path;
        let path = Path::new(std::ffi::OsStr::from_bytes(b"/home/me/caf\xe9"));
        let sent: wire::Path = WorkerPath::of_this_computer(path).into_wire();
        let received = WorkerPath::from_wire(sent).unwrap();
        assert_eq!(received.to_path_buf().as_deref(), Some(path));
        assert_eq!(received.file_name().as_deref(), Some("caf\u{fffd}"));
    }
}
