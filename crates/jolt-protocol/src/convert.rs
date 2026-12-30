//! The types of the messages from and to those that Jolt uses.

use std::fmt;
use std::path::{Path, PathBuf};

use jolt_git::{Change, CheckedOut, FileStatus, Pending, RepositoryState, Status, StatusRecord};

use crate::messages::{Branches, Changes, ChangesByKind, Greeting, ReadBranches, ReadChanges, ReadCheckedOut, ReadPending};
use crate::{WorkerPath, wire};

/// What a message lacks, or has that this version doesn't know.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unknown(pub &'static str);

impl From<std::convert::Infallible> for Unknown {
    fn from(never: std::convert::Infallible) -> Self {
        match never {}
    }
}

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

fn known_path(bytes: Vec<u8>) -> Result<PathBuf, Unknown> {
    path(bytes).ok_or(Unknown("path"))
}

fn paths(paths: Vec<Vec<u8>>) -> Result<Vec<PathBuf>, Unknown> {
    paths.into_iter().map(known_path).collect()
}

fn worker_paths(paths: Vec<wire::Path>) -> Result<Vec<WorkerPath>, Unknown> {
    paths.into_iter().map(TryInto::try_into).collect()
}

fn wire_paths(paths: Vec<WorkerPath>) -> Vec<wire::Path> {
    paths.into_iter().map(Into::into).collect()
}

fn folder(path: Option<wire::Path>) -> Result<WorkerPath, Unknown> {
    path.ok_or(Unknown("folder"))?.try_into()
}

/// Both ways between an enum of `worker.proto` and one of Jolt's.
macro_rules! values {
    ($wire:ident = $own:ty { $($wire_value:ident = $own_value:ident,)* }) => {
        impl From<$own> for wire::$wire {
            fn from(value: $own) -> Self {
                match value {
                    $(<$own>::$own_value => Self::$wire_value,)*
                }
            }
        }

        impl TryFrom<wire::$wire> for $own {
            type Error = Unknown;

            fn try_from(value: wire::$wire) -> Result<Self, Unknown> {
                match value {
                    wire::$wire::Unspecified => Err(Unknown(stringify!($wire))),
                    $(wire::$wire::$wire_value => Ok(Self::$own_value),)*
                }
            }
        }
    };
}

values!(RepositoryState = RepositoryState {
    Normal = Normal,
    Merging = Merging,
    Rebasing = Rebasing,
    Detached = Detached,
    CherryPicking = Grafting,
    Reverting = Reverting,
});

values!(FileStatus = FileStatus {
    Modified = Modified,
    Added = Added,
    Deleted = Deleted,
    Conflict = Conflict,
});

impl From<Greeting> for wire::Greeting {
    fn from(Greeting { version, oldest, requests }: Greeting) -> Self {
        Self { version, oldest, requests }
    }
}

impl From<wire::Greeting> for Greeting {
    fn from(wire::Greeting { version, oldest, requests }: wire::Greeting) -> Self {
        Self { version, oldest, requests }
    }
}

impl From<ReadCheckedOut> for wire::ReadCheckedOut {
    fn from(ReadCheckedOut { folder }: ReadCheckedOut) -> Self {
        Self { folder: Some(folder.into()) }
    }
}

impl TryFrom<wire::ReadCheckedOut> for ReadCheckedOut {
    type Error = Unknown;

    fn try_from(request: wire::ReadCheckedOut) -> Result<Self, Unknown> {
        Ok(Self { folder: folder(request.folder)? })
    }
}

impl From<Option<CheckedOut>> for wire::ReadCheckedOutAnswer {
    fn from(answer: Option<CheckedOut>) -> Self {
        let checked_out = answer.map(|CheckedOut { state, branch, detached_hash, tag }| wire::CheckedOut {
            state: wire::RepositoryState::from(state).into(),
            branch,
            detached_hash,
            tag,
        });
        Self { checked_out }
    }
}

impl TryFrom<wire::ReadCheckedOutAnswer> for Option<CheckedOut> {
    type Error = Unknown;

    fn try_from(answer: wire::ReadCheckedOutAnswer) -> Result<Self, Unknown> {
        let Some(checked_out) = answer.checked_out else { return Ok(None) };
        let state = checked_out.state().try_into()?;
        let wire::CheckedOut { branch, detached_hash, tag, .. } = checked_out;
        Ok(Some(CheckedOut { state, branch, detached_hash, tag }))
    }
}

impl From<ReadBranches> for wire::ReadBranches {
    fn from(ReadBranches { folders }: ReadBranches) -> Self {
        Self { folders: wire_paths(folders) }
    }
}

impl TryFrom<wire::ReadBranches> for ReadBranches {
    type Error = Unknown;

    fn try_from(request: wire::ReadBranches) -> Result<Self, Unknown> {
        Ok(Self { folders: worker_paths(request.folders)? })
    }
}

impl From<Branches> for wire::ReadBranchesAnswer {
    fn from(Branches(branches): Branches) -> Self {
        Self { branches: branches.into_iter().map(|name| wire::Branch { name }).collect() }
    }
}

impl From<wire::ReadBranchesAnswer> for Branches {
    fn from(answer: wire::ReadBranchesAnswer) -> Self {
        Self(answer.branches.into_iter().map(|branch| branch.name).collect())
    }
}

impl From<ReadPending> for wire::ReadPending {
    fn from(ReadPending { folder }: ReadPending) -> Self {
        Self { folder: Some(folder.into()) }
    }
}

impl TryFrom<wire::ReadPending> for ReadPending {
    type Error = Unknown;

    fn try_from(request: wire::ReadPending) -> Result<Self, Unknown> {
        Ok(Self { folder: folder(request.folder)? })
    }
}

impl From<Option<Pending>> for wire::ReadPendingAnswer {
    fn from(answer: Option<Pending>) -> Self {
        let pending = |Pending { changed, to_push }| wire::Pending { changed: changed as u64, to_push: to_push as u64 };
        Self { pending: answer.map(pending) }
    }
}

impl From<wire::ReadPendingAnswer> for Option<Pending> {
    fn from(answer: wire::ReadPendingAnswer) -> Self {
        let count = |count| usize::try_from(count).unwrap_or(usize::MAX);
        answer.pending.map(|wire::Pending { changed, to_push }| Pending { changed: count(changed), to_push: count(to_push) })
    }
}

impl From<ReadChanges> for wire::ReadChanges {
    fn from(ReadChanges { folder, by_stage, unsaved, unsaved_staged }: ReadChanges) -> Self {
        Self { folder: Some(folder.into()), by_stage, unsaved: wire_paths(unsaved), unsaved_staged: wire_paths(unsaved_staged) }
    }
}

impl TryFrom<wire::ReadChanges> for ReadChanges {
    type Error = Unknown;

    fn try_from(request: wire::ReadChanges) -> Result<Self, Unknown> {
        Ok(Self {
            folder: folder(request.folder)?,
            by_stage: request.by_stage,
            unsaved: worker_paths(request.unsaved)?,
            unsaved_staged: worker_paths(request.unsaved_staged)?,
        })
    }
}

impl From<Option<Changes>> for wire::ReadChangesAnswer {
    fn from(answer: Option<Changes>) -> Self {
        let changes = answer.map(|Changes { changes, prepared_message, commit_template }| {
            let kind = match changes {
                Err(error) => wire::changes::Kind::Error(error),
                Ok(ChangesByKind::Status(status)) => wire::changes::Kind::Status(status.into()),
                Ok(ChangesByKind::Records(records)) => {
                    wire::changes::Kind::Records(wire::StatusRecords { records: records.into_iter().map(Into::into).collect() })
                }
            };
            wire::Changes { kind: Some(kind), prepared_message, commit_template }
        });
        Self { changes }
    }
}

impl TryFrom<wire::ReadChangesAnswer> for Option<Changes> {
    type Error = Unknown;

    fn try_from(answer: wire::ReadChangesAnswer) -> Result<Self, Unknown> {
        let Some(wire::Changes { kind, prepared_message, commit_template }) = answer.changes else { return Ok(None) };
        let changes = match kind.ok_or(Unknown("changes"))? {
            wire::changes::Kind::Error(error) => Err(error),
            wire::changes::Kind::Status(status) => Ok(ChangesByKind::Status(status.try_into()?)),
            wire::changes::Kind::Records(records) => {
                Ok(ChangesByKind::Records(records.records.into_iter().map(TryInto::try_into).collect::<Result<_, _>>()?))
            }
        };
        Ok(Some(Changes { changes, prepared_message, commit_template }))
    }
}

impl From<Status> for wire::Status {
    fn from(Status { changes, unversioned, ignored }: Status) -> Self {
        let change = |Change { path, status, old_path }: Change| wire::Change {
            path: bytes(&path),
            status: wire::FileStatus::from(status).into(),
            old_path: old_path.as_deref().map(bytes),
        };
        let paths = |paths: Vec<PathBuf>| paths.iter().map(|path| bytes(path)).collect();
        Self { changes: changes.into_iter().map(change).collect(), unversioned: paths(unversioned), ignored: paths(ignored) }
    }
}

impl TryFrom<wire::Status> for Status {
    type Error = Unknown;

    fn try_from(status: wire::Status) -> Result<Self, Unknown> {
        let change = |change: wire::Change| -> Result<Change, Unknown> {
            let status = change.status().try_into()?;
            Ok(Change { path: known_path(change.path)?, status, old_path: change.old_path.map(known_path).transpose()? })
        };
        Ok(Self {
            changes: status.changes.into_iter().map(change).collect::<Result<_, _>>()?,
            unversioned: paths(status.unversioned)?,
            ignored: paths(status.ignored)?,
        })
    }
}

impl From<StatusRecord> for wire::StatusRecord {
    fn from(StatusRecord { index, work_tree, path, orig_path }: StatusRecord) -> Self {
        Self { index: index.into(), work_tree: work_tree.into(), path: bytes(&path), orig_path: orig_path.as_deref().map(bytes) }
    }
}

impl TryFrom<wire::StatusRecord> for StatusRecord {
    type Error = Unknown;

    fn try_from(record: wire::StatusRecord) -> Result<Self, Unknown> {
        let letter = |letter| char::from_u32(letter).ok_or(Unknown("status"));
        Ok(Self {
            index: letter(record.index)?,
            work_tree: letter(record.work_tree)?,
            path: known_path(record.path)?,
            orig_path: record.orig_path.map(known_path).transpose()?,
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
        let branches = Branches(vec![Some("main".into()), None, Some(String::new())]);
        let Some(Response::ReadBranches(arrived)) = received(Response::ReadBranches(branches.clone())) else { panic!("another answer") };
        assert_eq!(arrived, branches);
        let pending = Some(Pending { changed: 0, to_push: 2 });
        let Some(Response::ReadPending(arrived)) = received(Response::ReadPending(pending)) else { panic!("another answer") };
        assert_eq!(arrived, pending);
    }

    #[test]
    fn incomplete_messages_are_refused() {
        assert_eq!(ReadCheckedOut::try_from(wire::ReadCheckedOut::default()), Err(Unknown("folder")));
        // A state that a newer version has.
        let checked_out = Some(wire::CheckedOut { state: 99, ..Default::default() });
        assert_eq!(Option::<CheckedOut>::try_from(wire::ReadCheckedOutAnswer { checked_out }), Err(Unknown("RepositoryState")));
    }
}
