//! Paths of files that may be on another computer.
//!
//! None of them can be used with `std::fs`. `/Users/me/project` can exist on both computers, so what is meant for the other
//! one must never reach the files here.

use std::borrow::Cow;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::convert::{self, Field, Unknown};
use crate::wire;

/// A computer that a worker runs on.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Machine {
    /// The one that Jolt runs on.
    #[default]
    Local,
    /// A server, by what the user called it.
    Server(Arc<str>),
}

/// A file or folder of a project: on which machine, and its path there.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MachinePath {
    machine: Machine,
    path: WorkerPath,
}

impl MachinePath {
    pub fn new(machine: Machine, path: WorkerPath) -> Self {
        Self { machine, path }
    }

    /// One on the computer that Jolt runs on.
    pub fn local(path: &Path) -> Self {
        Self::new(Machine::Local, WorkerPath::of_this_computer(path))
    }

    pub fn machine(&self) -> &Machine {
        &self.machine
    }

    /// As the machine's worker is told it.
    pub fn on_machine(&self) -> &WorkerPath {
        &self.path
    }
}

/// How a system writes its paths.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Rules {
    Unix,
    Windows,
}

impl Rules {
    const HERE: Self = if cfg!(windows) { Self::Windows } else { Self::Unix };

    fn is_separator(self, byte: u8) -> bool {
        byte == b'/' || self == Self::Windows && byte == b'\\'
    }
}

/// The full path of a file or folder on the computer that a worker runs on. It follows the rules of that computer, which
/// `PathBuf` can't: that has the rules of the computer it is used on.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WorkerPath {
    rules: Rules,
    /// As the system has it, which need not be Unicode. Windows takes two separators, of which this has `\` only, so that a folder
    /// has one path: git tells some with `/`.
    text: Vec<u8>,
}

impl WorkerPath {
    fn new(rules: Rules, mut text: Vec<u8>) -> Self {
        if rules == Rules::Windows {
            text.iter_mut().filter(|byte| **byte == b'/').for_each(|byte| *byte = b'\\');
        }
        Self { rules, text }
    }

    /// For a worker, and for what Jolt knows to be local.
    pub fn of_this_computer(path: &Path) -> Self {
        Self::new(Rules::HERE, convert::bytes(path))
    }

    /// For a worker, whose own files these are. `None` if the path is of another system.
    pub fn to_path_buf(&self) -> Option<PathBuf> {
        (self.rules == Rules::HERE).then(|| convert::path(self.text.clone())).flatten()
    }

    /// The path of `name` in this folder. `name` may have several parts, divided by `/`.
    pub fn join(&self, name: &str) -> Self {
        let mut text = self.text.clone();
        if !text.last().is_some_and(|last| self.rules.is_separator(*last)) {
            text.push(self.separator());
        }
        text.extend(name.bytes().map(|byte| if byte == b'/' { self.separator() } else { byte }));
        Self { rules: self.rules, text }
    }

    /// The folder that it is in. `None` for the topmost.
    pub fn parent(&self) -> Option<Self> {
        let at = self.name_start().filter(|at| *at > 0)?;
        let mut end = at;
        // The separator stays only where the folder would be none without it: `/` and `C:\`.
        while end > self.root_length() && self.rules.is_separator(self.text[end - 1]) {
            end -= 1;
        }
        Some(Self { rules: self.rules, text: self.text[..end].to_vec() })
    }

    /// The last part, for people to read.
    pub fn file_name(&self) -> Option<Cow<'_, str>> {
        self.name_start().map(|at| String::from_utf8_lossy(&self.text[at..self.end()]))
    }

    /// Whether it is `folder` or in it.
    pub fn starts_with(&self, folder: &Self) -> bool {
        let (path, folder) = (&self.text[..self.end()], &folder.text[..folder.end()]);
        path.strip_prefix(folder).is_some_and(|rest| {
            let is_whole = |rest: &[u8]| rest.is_empty() || self.rules.is_separator(rest[0]);
            is_whole(rest) || folder.last().is_some_and(|last| self.rules.is_separator(*last))
        })
    }

    fn separator(&self) -> u8 {
        if self.rules == Rules::Windows { b'\\' } else { b'/' }
    }

    /// How much of the text is the topmost folder.
    fn root_length(&self) -> usize {
        match self.rules {
            Rules::Unix => 1,
            Rules::Windows if self.text.get(1) == Some(&b':') => 3,
            // `\\server\share\`.
            Rules::Windows => {
                let ends = self.text.iter().enumerate().skip(2).filter(|(_, byte)| self.rules.is_separator(**byte));
                ends.map(|(at, _)| at + 1).nth(1).unwrap_or(self.text.len())
            }
        }
        .min(self.text.len())
    }

    /// Where the text ends without separators after the last part.
    fn end(&self) -> usize {
        let last = self.text.iter().rposition(|byte| !self.rules.is_separator(*byte)).map_or(0, |at| at + 1);
        last.max(self.root_length())
    }

    fn name_start(&self) -> Option<usize> {
        let (root, end) = (self.root_length(), self.end());
        (end > root).then(|| self.text[..end].iter().rposition(|byte| self.rules.is_separator(*byte)).map_or(root, |at| at + 1))
    }
}

impl Field<wire::Path> for WorkerPath {
    fn into_wire(self) -> wire::Path {
        let system = match self.rules {
            Rules::Unix => wire::System::Unix,
            Rules::Windows => wire::System::Windows,
        };
        wire::Path { text: self.text, system: system.into() }
    }

    fn from_wire(path: wire::Path) -> Result<Self, Unknown> {
        let rules = match path.system() {
            wire::System::Unspecified => return Err(Unknown("system")),
            wire::System::Unix => Rules::Unix,
            wire::System::Windows => Rules::Windows,
        };
        if path.text.is_empty() { Err(Unknown("path")) } else { Ok(Self::new(rules, path.text)) }
    }
}

convert::required!(WorkerPath = Path);

/// For people to read.
impl fmt::Display for WorkerPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&String::from_utf8_lossy(&self.text))
    }
}

impl fmt::Debug for WorkerPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", String::from_utf8_lossy(&self.text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unix(text: &str) -> WorkerPath {
        WorkerPath::new(Rules::Unix, text.into())
    }

    fn windows(text: &str) -> WorkerPath {
        WorkerPath::new(Rules::Windows, text.into())
    }

    #[test]
    fn paths_follow_the_rules_of_their_system() {
        assert_eq!(unix("/home/me").join("a/b.rs"), unix("/home/me/a/b.rs"));
        assert_eq!(unix("/").join("a"), unix("/a"));
        assert_eq!(windows(r"C:\work").join("a/b.rs"), windows(r"C:\work\a\b.rs"));
        assert_eq!(unix(r"/home/a\b").file_name().as_deref(), Some(r"a\b"));
        assert_eq!(windows(r"C:\home/a\b").file_name().as_deref(), Some("b"));
        assert_eq!((windows("C:/work/a"), windows("C:/work/a").to_string().as_str()), (windows(r"C:\work\a"), r"C:\work\a"));
        assert_ne!(unix("/a/b"), unix(r"/a\b"));
    }

    #[test]
    fn each_folder_is_in_another_up_to_the_topmost() {
        let parents =
            |path: WorkerPath| std::iter::successors(path.parent(), WorkerPath::parent).map(|path| path.to_string()).collect::<Vec<_>>();
        assert_eq!(parents(unix("/home/me/a.rs")), ["/home/me", "/home", "/"]);
        assert_eq!(parents(unix("/home/me/")), ["/home", "/"]);
        assert_eq!(parents(windows(r"C:\work\a.rs")), [r"C:\work", r"C:\"]);
        assert_eq!(parents(windows(r"\\server\share\a\b")), [r"\\server\share\a", r"\\server\share\"]);
        assert_eq!(unix("/").file_name(), None);
        assert_eq!(windows(r"C:\").file_name(), None);
    }

    #[test]
    fn only_whole_names_are_in_a_folder() {
        let project = unix("/home/me/app");
        assert!(unix("/home/me/app/src").starts_with(&project) && project.starts_with(&project));
        assert!(project.starts_with(&unix("/home/me/")) && project.starts_with(&unix("/")));
        assert!(!unix("/home/me/app-two").starts_with(&project) && !unix("/home").starts_with(&project));
    }

    #[test]
    fn a_path_of_another_system_is_none_here() {
        let other = if cfg!(windows) { unix("/home/me") } else { windows(r"C:\work") };
        assert_eq!(other.to_path_buf(), None);
        let here = std::env::temp_dir();
        assert_eq!(WorkerPath::of_this_computer(&here).to_path_buf(), Some(here));
    }

    #[cfg(unix)]
    #[test]
    fn names_need_not_be_unicode() {
        use std::os::unix::ffi::OsStrExt;
        let path = Path::new(std::ffi::OsStr::from_bytes(b"/home/me/caf\xe9"));
        let sent: wire::Path = WorkerPath::of_this_computer(path).into_wire();
        let received = WorkerPath::from_wire(sent).unwrap();
        assert_eq!(received.to_path_buf().as_deref(), Some(path));
        assert_eq!(received.file_name().as_deref(), Some("caf\u{fffd}"));
    }
}
