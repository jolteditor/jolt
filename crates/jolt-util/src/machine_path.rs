//! Paths of files that may be on another computer.
//!
//! None of them can be used with `std::fs`. `/Users/me/project` can exist on both computers, so what is meant for the other
//! one must never reach the files here.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::path::{Component, Components, Display, Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

/// A computer that a worker runs on.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Machine {
    /// The one that Jolt runs on.
    #[default]
    Local,
    /// A server, by what the user called it.
    Server(Arc<str>),
}

impl Machine {
    /// A path that the machine's worker has told.
    pub fn path(&self, path: &WorkerPath) -> MachinePathBuf {
        MachinePathBuf::on(self, path)
    }
}

/// The path of a file or folder: on which machine, and its path there. It has what `Path` has, and is used like it, but nothing that
/// uses the disk takes it. One that starts at another folder, such as `src/main.rs`, has no machine until it is joined to that.
///
/// It is a text, as it is stored: one on a server is `ssh://SERVER/home/me/project`.
#[derive(Eq)]
#[repr(transparent)]
pub struct MachinePath(OsStr);

/// How the text of a path on a server starts.
const SERVER: &str = "ssh://";

impl MachinePath {
    /// Of this computer, unless the text names a server.
    pub fn new<S: AsRef<OsStr> + ?Sized>(text: &S) -> &Self {
        let text: *const OsStr = text.as_ref();
        // SAFETY: it is an `OsStr` in all but its type.
        unsafe { &*(text as *const Self) }
    }

    pub fn machine(&self) -> Machine {
        self.server().map_or(Machine::Local, |server| Machine::Server(server.into()))
    }

    fn server(&self) -> Option<&str> {
        let server = &self.0.as_encoded_bytes()[SERVER.len()..self.split()?];
        std::str::from_utf8(server).ok()
    }

    /// Where the path on the server starts, if it is on one.
    fn split(&self) -> Option<usize> {
        let rest = self.0.as_encoded_bytes().strip_prefix(SERVER.as_bytes())?;
        Some(SERVER.len() + rest.iter().position(|byte| *byte == b'/').unwrap_or(rest.len()))
    }

    /// The path on its machine. It isn't given to others, as it says nothing of the machine.
    fn there(&self) -> &Path {
        self.part(self.split().unwrap_or(0), self.0.len())
    }

    /// The bytes from `start` to `end`, which are next to a separator.
    fn part(&self, start: usize, end: usize) -> &Path {
        // SAFETY: a text that is cut where there is ASCII is one.
        Path::new(unsafe { OsStr::from_encoded_bytes_unchecked(&self.0.as_encoded_bytes()[start..end]) })
    }

    /// `path`, which is the first part of the one on the machine, with the machine.
    fn up_to(&self, path: &Path) -> &Self {
        Self::new(self.part(0, self.split().unwrap_or(0) + path.as_os_str().len()))
    }

    /// For what only the user's own computer has, such as its file manager. `None` for a path on a server.
    pub fn as_local(&self) -> Option<&Path> {
        if self.split().is_none() { Some(Path::new(&self.0)) } else { None }
    }

    /// As the machine's worker is told it.
    pub fn on_machine(&self) -> WorkerPath {
        if self.split().is_none() {
            return WorkerPath::of_this_computer(Path::new(&self.0));
        }
        let text = self.there().as_os_str().as_encoded_bytes();
        match text.strip_prefix(b"/") {
            Some(windows) if windows.get(1) == Some(&b':') || windows.starts_with(br"\\") => WorkerPath::of_windows(windows.to_vec()),
            _ => WorkerPath::of_unix(if text.is_empty() { b"/".to_vec() } else { text.to_vec() }),
        }
    }

    /// The whole text, with the server. [`Self::new`] takes it.
    pub fn as_os_str(&self) -> &OsStr {
        &self.0
    }

    /// The whole text, for files that Jolt keeps.
    pub fn to_stored(&self) -> Cow<'_, str> {
        self.0.to_string_lossy()
    }

    pub fn to_path_buf(&self) -> MachinePathBuf {
        MachinePathBuf(self.0.to_owned())
    }

    pub fn join(&self, path: impl AsRef<Self>) -> MachinePathBuf {
        let mut joined = self.to_path_buf();
        joined.push(path);
        joined
    }

    pub fn parent(&self) -> Option<&Self> {
        self.there().parent().map(|parent| self.up_to(parent))
    }

    pub fn ancestors(&self) -> impl Iterator<Item = &Self> {
        self.there().ancestors().map(|ancestor| self.up_to(ancestor))
    }

    pub fn file_name(&self) -> Option<&OsStr> {
        self.there().file_name()
    }

    pub fn file_stem(&self) -> Option<&OsStr> {
        self.there().file_stem()
    }

    pub fn extension(&self) -> Option<&OsStr> {
        self.there().extension()
    }

    pub fn with_file_name(&self, name: impl AsRef<OsStr>) -> MachinePathBuf {
        self.up_to(&self.there().with_file_name("")).join(Self::new(&name))
    }

    pub fn with_extension(&self, extension: impl AsRef<OsStr>) -> MachinePathBuf {
        let name = self.there().with_extension(extension);
        self.with_file_name(name.file_name().unwrap_or_default())
    }

    /// Without `.` and `..`, which go to the folder above.
    pub fn normalized(&self) -> MachinePathBuf {
        let mut path = Self::new(self.part(0, self.split().unwrap_or(0))).to_path_buf();
        for part in self.components() {
            match part {
                Component::ParentDir => _ = path.pop(),
                Component::CurDir => {}
                part => path.push(part),
            }
        }
        path
    }

    /// Without doubled separators and one at the end.
    pub fn tidy(&self) -> MachinePathBuf {
        let mut path = Self::new(self.part(0, self.split().unwrap_or(0))).to_path_buf();
        self.components().for_each(|part| path.push(part));
        path
    }

    /// A path in a text that is about this path's machine, such as one that the user typed.
    pub fn on_same_machine(&self, text: &str) -> MachinePathBuf {
        let Machine::Server(name) = self.machine() else { return text.into() };
        let has_drive = matches!(text.as_bytes(), [drive, b':', ..] if drive.is_ascii_alphabetic());
        if text.starts_with('/') {
            MachinePathBuf::on(&Machine::Server(name), &WorkerPath::of_unix(text.into()))
        } else if has_drive || text.starts_with(r"\\") {
            MachinePathBuf::on(&Machine::Server(name), &WorkerPath::of_windows(text.into()))
        } else {
            text.into()
        }
    }

    pub fn is_absolute(&self) -> bool {
        self.split().is_some() || self.there().is_absolute()
    }

    pub fn components(&self) -> Components<'_> {
        self.there().components()
    }

    pub fn iter(&self) -> std::path::Iter<'_> {
        self.there().iter()
    }

    pub fn starts_with(&self, folder: impl AsRef<Self>) -> bool {
        let folder = folder.as_ref();
        self.server() == folder.server() && self.there().starts_with(folder.there())
    }

    pub fn ends_with(&self, path: impl AsRef<Self>) -> bool {
        let path = path.as_ref();
        if path.split().is_some() { self == path } else { self.there().ends_with(path.there()) }
    }

    /// The path from `folder` to this one.
    pub fn strip_prefix(&self, folder: impl AsRef<Self>) -> Result<&Self, NotInside> {
        let folder = folder.as_ref();
        if self.server() != folder.server() {
            return Err(NotInside);
        }
        self.there().strip_prefix(folder.there()).map(Self::new).map_err(|_| NotInside)
    }

    /// For people to read, without the machine.
    pub fn display(&self) -> Display<'_> {
        self.there().display()
    }

    /// The same as a text.
    pub fn to_string_lossy(&self) -> Cow<'_, str> {
        self.there().to_string_lossy()
    }

    /// The same if it is Unicode.
    pub fn to_str(&self) -> Option<&str> {
        self.there().to_str()
    }
}

impl PartialEq for MachinePath {
    fn eq(&self, other: &Self) -> bool {
        self.server() == other.server() && self.there() == other.there()
    }
}

impl Hash for MachinePath {
    fn hash<H: Hasher>(&self, hasher: &mut H) {
        (self.server(), self.there()).hash(hasher);
    }
}

impl Ord for MachinePath {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.server(), self.there()).cmp(&(other.server(), other.there()))
    }
}

impl PartialOrd for MachinePath {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Debug for MachinePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl ToOwned for MachinePath {
    type Owned = MachinePathBuf;

    fn to_owned(&self) -> MachinePathBuf {
        self.to_path_buf()
    }
}

/// A [`MachinePath`] that is owned, as `PathBuf` is a `Path`.
#[derive(Clone, Default)]
pub struct MachinePathBuf(OsString);

/// As the text that [`MachinePath::to_stored`] gives.
impl serde::Serialize for MachinePath {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let text = self.0.to_str().ok_or_else(|| serde::ser::Error::custom("the path is not Unicode"))?;
        serializer.serialize_str(text)
    }
}

impl serde::Serialize for MachinePathBuf {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.as_path().serialize(serializer)
    }
}

impl<'de> serde::Deserialize<'de> for MachinePathBuf {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Self::from)
    }
}

impl MachinePathBuf {
    pub fn new() -> Self {
        Self::default()
    }

    /// What a machine's worker has told. A name on a server that isn't Unicode is changed on Windows, which has none such.
    pub fn on(machine: &Machine, path: &WorkerPath) -> Self {
        let text = path_of(path.text.clone()).unwrap_or_else(|| path.to_string().into());
        match machine {
            Machine::Local => Self(text.into()),
            Machine::Server(name) => {
                let mut whole = OsString::from(format!("{SERVER}{name}"));
                // Always, or what the server tells could change its name.
                if !path.text.starts_with(b"/") {
                    whole.push("/");
                }
                whole.push(text);
                Self(whole)
            }
        }
    }

    pub fn as_path(&self) -> &MachinePath {
        self
    }

    pub fn into_os_string(self) -> OsString {
        self.0
    }

    /// As with `PathBuf`, a full path takes the place of this one. It is one on the same machine if it doesn't name another.
    pub fn push(&mut self, path: impl AsRef<MachinePath>) {
        let path = path.as_ref();
        if path.split().is_some() {
            self.0 = path.0.to_owned();
        } else if let Some(split) = self.split() {
            let has_root = path.there().has_root();
            let kept = if has_root { self.part(0, split) } else { Path::new(&self.0) };
            let mut whole = kept.as_os_str().to_owned();
            let is_windows = whole.as_encoded_bytes().get(split + 2) == Some(&b':');
            let separator = if is_windows { "\\" } else { "/" };
            let ends = whole.as_encoded_bytes().last().is_some_and(|last| *last == b'/' || is_windows && *last == b'\\');
            if !has_root && !ends {
                whole.push(separator);
            }
            // What was made here may have the separators of this computer.
            match path.0.to_str().filter(|text| cfg!(windows) && text.contains('\\')) {
                Some(text) if !is_windows => whole.push(text.replace('\\', "/")),
                _ => whole.push(&path.0),
            }
            self.0 = whole;
        } else {
            let mut whole = PathBuf::from(std::mem::take(&mut self.0));
            whole.push(&path.0);
            self.0 = whole.into();
        }
    }

    pub fn pop(&mut self) -> bool {
        let Some(length) = self.parent().map(|parent| parent.0.len()) else { return false };
        self.0 = self.part(0, length).as_os_str().to_owned();
        true
    }

    pub fn set_extension(&mut self, extension: impl AsRef<OsStr>) {
        *self = self.with_extension(extension);
    }

    pub fn set_file_name(&mut self, name: impl AsRef<OsStr>) {
        *self = self.with_file_name(name);
    }
}

impl std::ops::Deref for MachinePathBuf {
    type Target = MachinePath;

    fn deref(&self) -> &MachinePath {
        MachinePath::new(&self.0)
    }
}

impl std::borrow::Borrow<MachinePath> for MachinePathBuf {
    fn borrow(&self) -> &MachinePath {
        self
    }
}

impl PartialEq for MachinePathBuf {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl Eq for MachinePathBuf {}

macro_rules! compared {
    ($(($one:ty, $other:ty)),*) => {$(
        impl PartialEq<$other> for $one {
            fn eq(&self, other: &$other) -> bool {
                let (one, other): (&MachinePath, &MachinePath) = (self.as_ref(), other.as_ref());
                one == other
            }
        }

        impl PartialEq<$one> for $other {
            fn eq(&self, other: &$one) -> bool {
                other == self
            }
        }
    )*};
}

compared!(
    (MachinePathBuf, MachinePath),
    (MachinePathBuf, &MachinePath),
    // None of these is equal to a path on a server.
    (MachinePathBuf, PathBuf),
    (MachinePathBuf, Path),
    (MachinePathBuf, &Path),
    (MachinePath, PathBuf),
    (MachinePath, Path),
    (&MachinePath, PathBuf),
    (&MachinePath, Path),
    (MachinePath, &Path)
);

impl Hash for MachinePathBuf {
    fn hash<H: Hasher>(&self, hasher: &mut H) {
        (**self).hash(hasher);
    }
}

impl Ord for MachinePathBuf {
    fn cmp(&self, other: &Self) -> Ordering {
        (**self).cmp(other)
    }
}

impl PartialOrd for MachinePathBuf {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Debug for MachinePathBuf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        (**self).fmt(f)
    }
}

/// A path of this computer or a text can be taken for one of these. The other way there is only [`MachinePath::as_local`].
impl<T: AsRef<OsStr> + ?Sized> From<&T> for MachinePathBuf {
    fn from(text: &T) -> Self {
        Self(text.as_ref().to_owned())
    }
}

macro_rules! from_texts {
    ($($text:ty),*) => {$(
        impl From<$text> for MachinePathBuf {
            fn from(text: $text) -> Self {
                Self(text.into())
            }
        }
    )*};
}

macro_rules! as_paths {
    ($($text:ty),*) => {$(
        impl AsRef<MachinePath> for $text {
            fn as_ref(&self) -> &MachinePath {
                MachinePath::new(self)
            }
        }
    )*};
}

from_texts!(String, OsString, PathBuf);
as_paths!(str, String, OsStr, OsString, Path, PathBuf, Component<'_>);

impl AsRef<MachinePath> for MachinePath {
    fn as_ref(&self) -> &MachinePath {
        self
    }
}

impl AsRef<MachinePath> for MachinePathBuf {
    fn as_ref(&self) -> &MachinePath {
        self
    }
}

impl AsRef<OsStr> for MachinePath {
    fn as_ref(&self) -> &OsStr {
        &self.0
    }
}

impl AsRef<OsStr> for MachinePathBuf {
    fn as_ref(&self) -> &OsStr {
        &self.0
    }
}

impl From<&MachinePath> for Arc<MachinePath> {
    fn from(path: &MachinePath) -> Self {
        let text: Arc<OsStr> = Arc::from(&path.0);
        // SAFETY: it is an `OsStr` in all but its type.
        unsafe { Arc::from_raw(Arc::into_raw(text) as *const MachinePath) }
    }
}

impl From<MachinePathBuf> for Arc<MachinePath> {
    fn from(path: MachinePathBuf) -> Self {
        path.as_path().into()
    }
}

impl From<&MachinePath> for Rc<MachinePath> {
    fn from(path: &MachinePath) -> Self {
        let text: Rc<OsStr> = Rc::from(&path.0);
        // SAFETY: the same.
        unsafe { Rc::from_raw(Rc::into_raw(text) as *const MachinePath) }
    }
}

impl From<MachinePathBuf> for Rc<MachinePath> {
    fn from(path: MachinePathBuf) -> Self {
        path.as_path().into()
    }
}

impl<'a> From<&'a MachinePath> for Cow<'a, MachinePath> {
    fn from(path: &'a MachinePath) -> Self {
        Self::Borrowed(path)
    }
}

impl From<MachinePathBuf> for Cow<'_, MachinePath> {
    fn from(path: MachinePathBuf) -> Self {
        Self::Owned(path)
    }
}

/// A path isn't in the folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotInside;

impl fmt::Display for NotInside {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the path is not in the folder")
    }
}

impl std::error::Error for NotInside {}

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
#[derive(Clone, PartialEq, Eq, Hash)]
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
        // One folder has one path, so none has two separators in a row, or one at its end. `\\\\server` begins with two.
        let mut last = None;
        let mut at = 0;
        text.retain(|byte| {
            let is_double = at > 1 - usize::from(rules == Rules::Unix) && last == Some(*byte) && rules.is_separator(*byte);
            (last, at) = (Some(*byte), at + 1);
            !is_double
        });
        let mut path = Self { rules, text };
        path.text.truncate(path.end());
        path
    }

    /// From a message.
    pub fn of_unix(text: Vec<u8>) -> Self {
        Self::new(Rules::Unix, text)
    }

    pub fn of_windows(text: Vec<u8>) -> Self {
        Self::new(Rules::Windows, text)
    }

    pub fn is_of_windows(&self) -> bool {
        self.rules == Rules::Windows
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.text
    }

    /// For a worker, and for what Jolt knows to be local.
    pub fn of_this_computer(path: &Path) -> Self {
        Self::new(Rules::HERE, path.as_os_str().as_encoded_bytes().to_vec())
    }

    /// For a worker, whose own files these are. `None` if the path is of another system.
    pub fn to_path_buf(&self) -> Option<PathBuf> {
        (self.rules == Rules::HERE).then(|| path_of(self.text.clone())).flatten()
    }

    /// The path of `name` in this folder. `name` may have several parts, divided by `/`.
    pub fn join(&self, name: &str) -> Self {
        let mut text = self.text.clone();
        if !text.last().is_some_and(|last| self.rules.is_separator(*last)) {
            text.push(self.separator());
        }
        text.extend(name.bytes().map(|byte| if byte == b'/' { self.separator() } else { byte }));
        Self::new(self.rules, text)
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

/// By their parts, as with `Path`: what is in a folder comes before what has a longer name.
impl Ord for WorkerPath {
    fn cmp(&self, other: &Self) -> Ordering {
        let key = |path: &Self, byte: &u8| if path.rules.is_separator(*byte) { 0 } else { *byte };
        let bytes = self.text.iter().map(|byte| key(self, byte)).cmp(other.text.iter().map(|byte| key(other, byte)));
        bytes.then_with(|| self.rules.cmp(&other.rules))
    }
}

impl PartialOrd for WorkerPath {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// `None` for what can't be a path on this system.
pub fn path_of(bytes: Vec<u8>) -> Option<PathBuf> {
    #[cfg(unix)]
    return Some(PathBuf::from(<std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(bytes)));
    #[cfg(not(unix))]
    return String::from_utf8(bytes).ok().map(PathBuf::from);
}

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

    #[test]
    fn a_folder_has_one_path() {
        assert_eq!((unix("/home//me/"), unix("/")), (unix("/home/me"), unix("//")));
        assert_eq!((windows(r"C:\\work\"), windows(r"\\server\share\a")), (windows(r"C:\work"), windows(r"//server/share//a/")));
        assert_eq!(windows(r"\\server\share\a").to_string(), r"\\server\share\a");
    }

    #[test]
    fn they_are_in_the_order_of_their_parts() {
        let names = ["/a", "/a/b", "/a/b/c", "/a-b", "/a.b", "/b"];
        let std_order = names.map(PathBuf::from);
        assert!(std_order.is_sorted() && names.map(unix).is_sorted());
    }

    #[test]
    fn a_path_has_its_machine_with_it() {
        let (project, file) = (MachinePath::new("ssh://a/work/app"), MachinePath::new("ssh://a/work/app/src/main.rs"));
        assert_eq!(project.join("src").join("main.rs"), file.to_owned());
        assert_eq!(project.join("/etc/hosts").as_path(), MachinePath::new("ssh://a/etc/hosts"));
        assert_eq!(project.join(MachinePath::new("ssh://b/x")).as_path(), MachinePath::new("ssh://b/x"));
        assert_eq!(file.strip_prefix(project), Ok(MachinePath::new("src/main.rs")));
        assert_eq!(project.strip_prefix(project), Ok(MachinePath::new("")));
        assert_eq!(project.strip_prefix("ssh://a/"), Ok(MachinePath::new("work/app")));
        assert_eq!(file.strip_prefix("ssh://b/work/app"), Err(NotInside));
        assert!(!file.starts_with("/work/app") && !MachinePath::new("/work/app").starts_with(project) && file.starts_with(project));
        assert_ne!(project, MachinePath::new("ssh://b/work/app"));
        assert_ne!(project, MachinePath::new("/work/app"));
        assert_eq!((file.machine(), file.as_local()), (Machine::Server("a".into()), None));
        assert_eq!((file.with_file_name("lib.rs"), file.with_extension("md")), (project.join("src/lib.rs"), project.join("src/main.md")));
        assert_eq!(
            (file.to_string_lossy().as_ref(), file.display().to_string().as_str()),
            ("/work/app/src/main.rs", "/work/app/src/main.rs")
        );
        assert_eq!((file.file_name(), file.extension()), (Some("main.rs".as_ref()), Some("rs".as_ref())));
        let here = std::env::temp_dir().join("a");
        assert_eq!((MachinePath::new(&here).as_local(), MachinePath::new(&here).machine()), (Some(here.as_path()), Machine::Local));
    }

    #[test]
    fn the_folders_above_end_with_the_server() {
        let above: Vec<_> = MachinePath::new("ssh://a/work/app").ancestors().collect();
        assert_eq!(above, ["ssh://a/work/app", "ssh://a/work", "ssh://a/"].map(MachinePath::new));
        let mut path = MachinePathBuf::from("ssh://a/work");
        assert!(path.pop() && !path.pop());
        assert_eq!((path.as_path(), path.join("x").as_path()), (MachinePath::new("ssh://a/"), MachinePath::new("ssh://a/x")));
        assert_eq!(MachinePath::new("a/b").parent(), Some(MachinePath::new("a")));
        assert_eq!(MachinePath::new("ssh://a/work/./app/../../../x").normalized(), MachinePath::new("ssh://a/x"));
        assert_eq!(MachinePath::new("/work/../x/./y").normalized(), MachinePath::new("/x/y"));
    }

    #[test]
    fn they_are_the_same_as_paths_here() {
        let texts = ["/a", "/a/b/", "/a//b", "/a-b", "/a.b/c.d", "a", "", "a/../b", "/"];
        for one in texts {
            let (path, own) = (Path::new(one), MachinePath::new(one));
            assert_eq!(own.parent().map(MachinePath::as_os_str), path.parent().map(Path::as_os_str), "{one}");
            assert_eq!(own.with_extension("x"), MachinePathBuf::from(path.with_extension("x")), "{one}");
            assert_eq!(own.with_file_name("x"), MachinePathBuf::from(path.with_file_name("x")), "{one}");
            for text in texts {
                let (other_path, other) = (Path::new(text), MachinePath::new(text));
                assert_eq!((own == other, own.cmp(other)), (path == other_path, path.cmp(other_path)), "{one} {text}");
                assert_eq!(own.join(other).as_os_str(), path.join(other_path).as_os_str(), "{one} {text}");
                assert_eq!(own.starts_with(other), path.starts_with(other_path), "{one} {text}");
            }
        }
    }

    #[test]
    fn workers_have_them_without_the_machine() {
        let machine = Machine::Server("me@box:22".into());
        for (path, stored) in [
            (unix("/home/me"), "ssh://me@box:22/home/me"),
            (unix("/"), "ssh://me@box:22/"),
            (windows(r"C:\work"), r"ssh://me@box:22/C:\work"),
            (windows(r"\\server\share\a"), r"ssh://me@box:22/\\server\share\a"),
        ] {
            let own = MachinePathBuf::on(&machine, &path);
            assert_eq!((own.to_stored().as_ref(), own.on_machine(), own.machine()), (stored, path, machine.clone()));
        }
        assert_eq!(MachinePathBuf::on(&Machine::Server("a".into()), &unix("b/x")).machine(), Machine::Server("a".into()));
        let project = MachinePathBuf::on(&machine, &windows(r"C:\work"));
        assert_eq!(project.join("a").on_machine(), windows(r"C:\work\a"));
        let here = std::env::temp_dir();
        assert_eq!(MachinePathBuf::on(&Machine::Local, &MachinePath::new(&here).on_machine()), MachinePathBuf::from(here));
    }

    #[test]
    fn a_text_about_a_machine_is_a_path_there() {
        let project = MachinePath::new("ssh://box/home/me/work");
        for (text, path) in [("/etc//hosts/", "ssh://box/etc/hosts"), (r"C:\work", r"ssh://box/C:\work"), ("src/a.rs", "src/a.rs")] {
            assert_eq!(project.on_same_machine(text), MachinePath::new(path));
        }
        assert_eq!(MachinePath::new("/work").on_same_machine("/etc/hosts"), MachinePath::new("/etc/hosts"));
        assert_eq!(MachinePath::new("ssh://box/home//me/").tidy().as_os_str(), "ssh://box/home/me");
        assert_eq!(MachinePath::new("a//b/").tidy().as_os_str(), if cfg!(windows) { r"a\b" } else { "a/b" });
    }
}
