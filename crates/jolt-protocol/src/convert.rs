//! The types of the messages from and to those that Jolt uses.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::hash::Hash;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::messages::Greeting;
use crate::wire;

/// The field that a message lacks, or whose value this version doesn't know.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unknown(pub &'static str);

/// A value that isn't known, in a field that the message with it names.
pub(crate) const NOT_KNOWN: Unknown = Unknown("");

impl fmt::Display for Unknown {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

/// The bytes that the system has for a path.
pub(crate) fn bytes(path: &Path) -> Vec<u8> {
    path.as_os_str().as_encoded_bytes().to_vec()
}

/// `None` for what can't be a path on this system.
pub(crate) fn path(bytes: Vec<u8>) -> Option<PathBuf> {
    #[cfg(unix)]
    return Some(PathBuf::from(<std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(bytes)));
    #[cfg(not(unix))]
    return String::from_utf8(bytes).ok().map(PathBuf::from);
}

/// What a message has as a `Wire`.
pub(crate) trait Field<Wire>: Sized {
    fn into_wire(self) -> Wire;
    fn from_wire(wire: Wire) -> Result<Self, Unknown>;
}

fn read<Wire, T: Field<Wire>>(wire: Wire, name: &'static str) -> Result<T, Unknown> {
    T::from_wire(wire).map_err(|unknown| if unknown == NOT_KNOWN { Unknown(name) } else { unknown })
}

/// What messages have as it is.
macro_rules! as_it_is {
    ($($own:ty),*) => {$(
        impl Field<$own> for $own {
            fn into_wire(self) -> $own {
                self
            }

            fn from_wire(wire: $own) -> Result<Self, Unknown> {
                Ok(wire)
            }
        }
    )*};
}

as_it_is!(String, bool, u8, u32, u64, i32, i64, HashMap<String, String>);

impl<Wire, T: Field<Wire>> Field<Option<Wire>> for Option<T> {
    fn into_wire(self) -> Option<Wire> {
        self.map(T::into_wire)
    }

    fn from_wire(wire: Option<Wire>) -> Result<Self, Unknown> {
        wire.map(T::from_wire).transpose()
    }
}

impl<Wire, T: Field<Wire>> Field<Vec<Wire>> for Vec<T> {
    fn into_wire(self) -> Vec<Wire> {
        self.into_iter().map(T::into_wire).collect()
    }

    fn from_wire(wire: Vec<Wire>) -> Result<Self, Unknown> {
        wire.into_iter().map(T::from_wire).collect()
    }
}

impl<Wire, T: Field<Wire> + Eq + Hash> Field<Vec<Wire>> for HashSet<T> {
    fn into_wire(self) -> Vec<Wire> {
        self.into_iter().map(T::into_wire).collect()
    }

    fn from_wire(wire: Vec<Wire>) -> Result<Self, Unknown> {
        wire.into_iter().map(T::from_wire).collect()
    }
}

/// One that is given from a repository's root.
impl Field<Vec<u8>> for PathBuf {
    fn into_wire(self) -> Vec<u8> {
        bytes(&self)
    }

    fn from_wire(wire: Vec<u8>) -> Result<Self, Unknown> {
        path(wire).ok_or(NOT_KNOWN)
    }
}

impl Field<u64> for usize {
    fn into_wire(self) -> u64 {
        self as u64
    }

    fn from_wire(wire: u64) -> Result<Self, Unknown> {
        Ok(wire.try_into().unwrap_or(Self::MAX))
    }
}

/// In milliseconds since 1970.
impl Field<u64> for SystemTime {
    fn into_wire(self) -> u64 {
        self.duration_since(UNIX_EPOCH).map_or(0, |time| time.as_millis() as u64)
    }

    fn from_wire(wire: u64) -> Result<Self, Unknown> {
        UNIX_EPOCH.checked_add(Duration::from_millis(wire)).ok_or(NOT_KNOWN)
    }
}

impl Field<u32> for char {
    fn into_wire(self) -> u32 {
        self.into()
    }

    fn from_wire(wire: u32) -> Result<Self, Unknown> {
        char::from_u32(wire).ok_or(NOT_KNOWN)
    }
}

/// Protobuf leaves out any message that is in another. Where Jolt has no `Option` for it, it has to be there.
macro_rules! required {
    ($own:ty = $wire:ident) => {
        impl $crate::convert::Field<Option<wire::$wire>> for $own {
            fn into_wire(self) -> Option<wire::$wire> {
                Some($crate::convert::Field::into_wire(self))
            }

            fn from_wire(wire: Option<wire::$wire>) -> Result<Self, $crate::convert::Unknown> {
                $crate::convert::Field::from_wire(wire.ok_or($crate::convert::NOT_KNOWN)?)
            }
        }
    };
}
pub(crate) use required;

/// Messages that have the same fields as a type of Jolt's. One that either gets doesn't compile until the other has it.
macro_rules! messages {
    ($($own:ident = $wire:ident { $($field:ident),* $(,)? })*) => {$(
        impl Field<wire::$wire> for $own {
            fn into_wire(self) -> wire::$wire {
                let Self { $($field),* } = self;
                wire::$wire { $($field: Field::into_wire($field)),* }
            }

            fn from_wire(wire: wire::$wire) -> Result<Self, Unknown> {
                let wire::$wire { $($field),* } = wire;
                Ok(Self { $($field: read($field, stringify!($field))?),* })
            }
        }

        required!($own = $wire);
    )*};
}

/// Messages that have a single field, for a type that can't be one itself: a list, or what may be missing.
macro_rules! wrapped {
    ($($own:ty = $wire:ident { $field:ident })*) => {$(
        impl Field<wire::$wire> for $own {
            fn into_wire(self) -> wire::$wire {
                wire::$wire { $field: Field::into_wire(self) }
            }

            fn from_wire(wire: wire::$wire) -> Result<Self, Unknown> {
                read(wire.$field, stringify!($field))
            }
        }
    )*};
}

/// Answers that have a value, or what git says if it fails.
macro_rules! results {
    ($($own:ty = $wire:ident { $field:ident })*) => {$(
        impl Field<wire::$wire> for Result<$own, Error> {
            fn into_wire(self) -> wire::$wire {
                match self {
                    Ok(value) => wire::$wire { error: None, $field: Field::into_wire(value) },
                    Err(error) => wire::$wire { error: Some(error.0), ..Default::default() },
                }
            }

            fn from_wire(wire: wire::$wire) -> Result<Self, Unknown> {
                Ok(match wire.error {
                    Some(error) => Err(Error(error)),
                    None => Ok(read(wire.$field, stringify!($field))?),
                })
            }
        }
    )*};
}

/// Enums that have the same values as one of Jolt's.
macro_rules! values {
    ($($own:ident = $wire:ident { $($own_value:ident = $wire_value:ident,)* })*) => {$(
        impl Field<i32> for $own {
            fn into_wire(self) -> i32 {
                match self {
                    $(Self::$own_value => wire::$wire::$wire_value,)*
                }
                .into()
            }

            fn from_wire(wire: i32) -> Result<Self, Unknown> {
                match wire::$wire::try_from(wire) {
                    $(Ok(wire::$wire::$wire_value) => Ok(Self::$own_value),)*
                    Ok(wire::$wire::Unspecified) | Err(_) => Err(NOT_KNOWN),
                }
            }
        }
    )*};
}

/// Enums whose cases have values of their own, each as a case of the message's `oneof kind`: nothing, one value, or several in a
/// message.
macro_rules! choices {
    ($($own:ident = $wire:ident in $module:ident {
        $($case:ident $(($value:ident))? $({ $($field:ident),* } as $message:ident)?,)*
    })*) => {$(
        impl Field<wire::$wire> for $own {
            fn into_wire(self) -> wire::$wire {
                let kind = match self {
                    $(Self::$case $(($value))? $({ $($field),* })? => {
                        wire::$module::Kind::$case(choices!(into: $(($value))? $({ $($field),* } $message)?))
                    })*
                };
                wire::$wire { kind: Some(kind) }
            }

            fn from_wire(wire: wire::$wire) -> Result<Self, Unknown> {
                match wire.kind.ok_or(NOT_KNOWN)? {
                    $(wire::$module::Kind::$case(value) => choices!(from: value, $own, $case $(($value))? $({ $($field),* } $message)?),)*
                }
            }
        }

        required!($own = $wire);
    )*};

    (into: ) => { wire::Nothing {} };
    (into: ($value:ident)) => { Field::into_wire($value) };
    (into: { $($field:ident),* } $message:ident) => { wire::$message { $($field: Field::into_wire($field)),* } };

    (from: $wire:ident, $own:ident, $case:ident) => {{
        let wire::Nothing {} = $wire;
        Ok($own::$case)
    }};
    (from: $wire:ident, $own:ident, $case:ident ($value:ident)) => { Field::from_wire($wire).map($own::$case) };
    (from: $wire:ident, $own:ident, $case:ident { $($field:ident),* } $message:ident) => {{
        let wire::$message { $($field),* } = $wire;
        Ok($own::$case { $($field: read($field, stringify!($field))?),* })
    }};
}

mod file_commands;
mod file_folders;
mod file_info;
mod files;
mod git_branches;
mod git_commits;
mod git_console;
mod git_file_changes;
mod git_file_history;
mod git_files;
mod git_index;
mod git_log;
mod git_operations;
mod git_remotes;
mod git_repositories;
mod git_rewriting;
mod git_stashes;
mod git_tags;
mod language_servers;
mod machine;
mod search;

messages! {
    Greeting = Greeting { version, oldest, requests }
}

#[cfg(test)]
mod tests {
    use jolt_git::{Change, CheckedOut, FileStatus, Pending, Status, StatusRecord};

    use super::*;
    use crate::messages::Response;
    use crate::{GitChanges, GitChangesByKind, ReadGitCheckedOut};

    /// What arrives of an answer.
    fn received(answer: Response) -> Option<Response> {
        let response = wire::Response { number: 1, kind: Some(answer.encoded()) };
        let message = wire::encoded(wire::envelope::Kind::Response(response));
        let Ok(Some(wire::envelope::Kind::Response(response))) = wire::decoded(&message) else { panic!("another message") };
        Response::decoded(response.kind.unwrap()).unwrap()
    }

    #[test]
    fn answers_arrive_as_they_were_sent() {
        let change = |path: &str, status, old_path: Option<&str>| Change { path: path.into(), status, old_path: old_path.map(Into::into) };
        let status = Status {
            changes: vec![change("a", FileStatus::Modified, None), change("b", FileStatus::Conflict, Some("c"))],
            unversioned: vec!["new".into()],
            ignored: vec!["target/".into()],
        };
        let records = vec![StatusRecord { index: 'R', work_tree: ' ', path: "b".into(), orig_path: Some("a".into()) }];
        let kinds = [Ok(GitChangesByKind::Status(status)), Ok(GitChangesByKind::Records(records)), Err("fatal".to_owned())];
        let changes =
            kinds.map(|changes| Some(GitChanges { changes, prepared_message: Some("Merge".into()), commit_template: None, head: None }));
        for changes in changes.into_iter().chain([None]) {
            let Some(Response::ReadGitChanges(arrived)) = received(Response::ReadGitChanges(changes.clone())) else {
                panic!("another answer")
            };
            assert_eq!(arrived, changes);
        }
    }

    #[test]
    fn lists_keep_what_is_missing() {
        let branches = vec![Some("main".into()), None, Some(String::new())];
        let Some(Response::ReadGitCurrentBranches(arrived)) = received(Response::ReadGitCurrentBranches(branches.clone())) else {
            panic!("another answer")
        };
        assert_eq!(arrived, branches);
        let pending = Some(Pending { changed: 0, to_push: 2 });
        let Some(Response::ReadGitPending(arrived)) = received(Response::ReadGitPending(pending)) else { panic!("another answer") };
        assert_eq!(arrived, pending);
    }

    #[test]
    fn incomplete_messages_are_refused() {
        assert_eq!(ReadGitCheckedOut::from_wire(wire::ReadGitCheckedOut::default()), Err(Unknown("folder")));
        // A state that a newer version has.
        let checked_out = Some(wire::GitCheckedOut { state: 99, ..Default::default() });
        assert_eq!(Option::<CheckedOut>::from_wire(wire::ReadGitCheckedOutAnswer { checked_out }), Err(Unknown("state")));
    }
}
