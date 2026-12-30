//! The types of the messages from and to those that Jolt uses.

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use jolt_git::{Change, CheckedOut, Error, FileStatus, Pending, RepositoryState, Status, StatusRecord};

use crate::messages::{
    AddWorktree, AddedWorktree, BranchInUse, Changes, ChangesByKind, DeleteUnchangedWorktree, DeleteWorktree, Deletion, FileInRepository,
    FileState, FindRepositories, FindRoots, Greeting, LocalBranch, MeasureWorktree, Origin, ReadBranches, ReadChanges, ReadCheckedOut,
    ReadFileState, ReadOrigin, ReadPending, ReadRefs, ReadRepositories, ReadWorktreeLoss, ReadWorktreePending, Refs, Repository,
    RepositoryAtHome, RepositoryStatus, Worktree, WorktreeLoss, WorktreeOf,
};
use crate::path::WorkerPath;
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

as_it_is!(String, bool, u32, u64);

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

/// Git's message.
impl Field<String> for Error {
    fn into_wire(self) -> String {
        self.0
    }

    fn from_wire(wire: String) -> Result<Self, Unknown> {
        Ok(Self(wire))
    }
}

/// Its error, if there was one.
impl Field<Option<String>> for Result<(), Error> {
    fn into_wire(self) -> Option<String> {
        self.err().into_wire()
    }

    fn from_wire(wire: Option<String>) -> Result<Self, Unknown> {
        Ok(wire.map_or(Ok(()), |error| Err(Error(error))))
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

/// Enums that have the same values as one of Jolt's.
macro_rules! values {
    ($($wire:ident = $own:ident { $($wire_value:ident = $own_value:ident,)* })*) => {$(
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

values! {
    RepositoryState = RepositoryState {
        Normal = Normal,
        Merging = Merging,
        Rebasing = Rebasing,
        Detached = Detached,
        CherryPicking = Grafting,
        Reverting = Reverting,
    }
    FileStatus = FileStatus {
        Modified = Modified,
        Added = Added,
        Deleted = Deleted,
        Conflict = Conflict,
    }
}

messages! {
    Greeting = Greeting { version, oldest, requests }

    ReadCheckedOut = ReadCheckedOut { folder }
    CheckedOut = CheckedOut { state, branch, detached_hash, tag }
    ReadBranches = ReadBranches { folders }
    ReadPending = ReadPending { folder }
    Pending = Pending { changed, to_push }
    ReadRepositories = ReadRepositories { folders, with_commits }
    Repository = Repository { root, branch, is_worktree, has_commits, shared, main_branch, worktrees, name }
    Worktree = Worktree { folder, branch, detached_hash, is_main, is_locked, is_there, message, last_used, is_merged, commit }
    ReadWorktreePending = ReadWorktreePending { folder, worktree }
    MeasureWorktree = MeasureWorktree { folder }
    ReadRefs = ReadRefs { folder }
    Refs = Refs { current, head, locals, remotes, tags, recent, has_remotes, default_branch }
    LocalBranch = LocalBranch { name, upstream, incoming, outgoing, worktree }
    AddWorktree = AddWorktree { folder, worktree, from, branch, is_trusted, shares_branch }
    BranchInUse = BranchInUse { branch, folder, error }
    ReadWorktreeLoss = ReadWorktreeLoss { folder, worktree }
    WorktreeLoss = WorktreeLoss { files, commits, worktrees, branch, is_detached }
    DeleteWorktree = DeleteWorktree { folder, worktree, files_first }
    DeleteUnchangedWorktree = DeleteUnchangedWorktree { folder, worktree, commit, with_branch }
    Deletion = Deletion { is_gone, error }
    ReadFileState = ReadFileState { path, known }
    FindRoots = FindRoots { paths }
    FileState = FileState { is_folder, in_repository }
    FileInRepository = FileInRepository { root, path, is_tracked, is_untracked, is_ignored, is_conflicted, statuses, repository }
    RepositoryStatus = RepositoryStatus { state, has_changes, has_conflicts, has_stashes, has_commits, has_remotes }
    ReadOrigin = ReadOrigin { folder }
    Origin = Origin { branch, remote, worktree_of }
    WorktreeOf = WorktreeOf { shared, main }
    FindRepositories = FindRepositories {}
    RepositoryAtHome = RepositoryAtHome { folder, branch, last_used }
    ReadChanges = ReadChanges { folder, by_stage, unsaved, unsaved_staged }
    Changes = Changes { changes, prepared_message, commit_template }
    Status = Status { changes, unversioned, ignored }
    Change = Change { path, status, old_path }
    StatusRecord = StatusRecord { index, work_tree, path, orig_path }
}

wrapped! {
    Option<CheckedOut> = ReadCheckedOutAnswer { checked_out }
    Vec<Option<String>> = ReadBranchesAnswer { branches }
    Option<String> = Branch { name }
    Option<Pending> = ReadPendingAnswer { pending }
    Option<Pending> = ReadWorktreePendingAnswer { pending }
    Option<u64> = MeasureWorktreeAnswer { size }
    Vec<Option<Repository>> = ReadRepositoriesAnswer { repositories }
    Option<Repository> = FoundRepository { repository }
    Option<Refs> = ReadRefsAnswer { refs }
    AddedWorktree = AddWorktreeAnswer { added }
    Option<WorktreeLoss> = ReadWorktreeLossAnswer { loss }
    Result<(), Error> = DeleteWorktreeAnswer { error }
    Deletion = DeleteUnchangedWorktreeAnswer { deletion }
    FileState = ReadFileStateAnswer { state }
    Vec<Option<WorkerPath>> = FindRootsAnswer { roots }
    Option<WorkerPath> = FoundRoot { root }
    Origin = ReadOriginAnswer { origin }
    Vec<RepositoryAtHome> = FindRepositoriesAnswer { repositories }
    Option<Changes> = ReadChangesAnswer { changes }
    Vec<StatusRecord> = StatusRecords { records }
}

impl Field<Option<wire::changes::Changes>> for Result<ChangesByKind, String> {
    fn into_wire(self) -> Option<wire::changes::Changes> {
        Some(match self {
            Err(error) => wire::changes::Changes::Error(error),
            Ok(ChangesByKind::Status(status)) => wire::changes::Changes::Status(status.into_wire()),
            Ok(ChangesByKind::Records(records)) => wire::changes::Changes::Records(records.into_wire()),
        })
    }

    fn from_wire(wire: Option<wire::changes::Changes>) -> Result<Self, Unknown> {
        Ok(match wire.ok_or(NOT_KNOWN)? {
            wire::changes::Changes::Error(error) => Err(error),
            wire::changes::Changes::Status(status) => Ok(ChangesByKind::Status(Field::from_wire(status)?)),
            wire::changes::Changes::Records(records) => Ok(ChangesByKind::Records(Field::from_wire(records)?)),
        })
    }
}

impl Field<Option<wire::add_worktree_answer::Added>> for AddedWorktree {
    fn into_wire(self) -> Option<wire::add_worktree_answer::Added> {
        use wire::add_worktree_answer::Added;
        Some(match self {
            Self::Made(folder) => Added::Made(folder.into_wire()),
            Self::Cancelled => Added::Cancelled(wire::Cancelled {}),
            Self::InUse(in_use) => Added::InUse(in_use.into_wire()),
            Self::Failed(error) => Added::Error(error.into_wire()),
        })
    }

    fn from_wire(wire: Option<wire::add_worktree_answer::Added>) -> Result<Self, Unknown> {
        use wire::add_worktree_answer::Added;
        Ok(match wire.ok_or(NOT_KNOWN)? {
            Added::Made(folder) => Self::Made(Field::from_wire(folder)?),
            Added::Cancelled(wire::Cancelled {}) => Self::Cancelled,
            Added::InUse(in_use) => Self::InUse(Field::from_wire(in_use)?),
            Added::Error(error) => Self::Failed(Error(error)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messages::Response;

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
        let kinds = [Ok(ChangesByKind::Status(status)), Ok(ChangesByKind::Records(records)), Err("fatal".to_owned())];
        let changes = kinds.map(|changes| Some(Changes { changes, prepared_message: Some("Merge".into()), commit_template: None }));
        for changes in changes.into_iter().chain([None]) {
            let Some(Response::ReadChanges(arrived)) = received(Response::ReadChanges(changes.clone())) else { panic!("another answer") };
            assert_eq!(arrived, changes);
        }
    }

    #[test]
    fn lists_keep_what_is_missing() {
        let branches = vec![Some("main".into()), None, Some(String::new())];
        let Some(Response::ReadBranches(arrived)) = received(Response::ReadBranches(branches.clone())) else { panic!("another answer") };
        assert_eq!(arrived, branches);
        let pending = Some(Pending { changed: 0, to_push: 2 });
        let Some(Response::ReadPending(arrived)) = received(Response::ReadPending(pending)) else { panic!("another answer") };
        assert_eq!(arrived, pending);
    }

    #[test]
    fn incomplete_messages_are_refused() {
        assert_eq!(ReadCheckedOut::from_wire(wire::ReadCheckedOut::default()), Err(Unknown("folder")));
        // A state that a newer version has.
        let checked_out = Some(wire::CheckedOut { state: 99, ..Default::default() });
        assert_eq!(Option::<CheckedOut>::from_wire(wire::ReadCheckedOutAnswer { checked_out }), Err(Unknown("state")));
    }
}
