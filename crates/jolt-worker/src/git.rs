//! Git.

use std::path::PathBuf;

use jolt_git::Repository;
use jolt_protocol::{Changes, ChangesByKind, ReadChanges, WorkerPath};

use crate::unsaved::Unsaved;

/// The repository that a project's folder is in, if the project is trusted.
pub(crate) fn repository(folder: &WorkerPath) -> Option<Repository> {
    Repository::discover(&folder.to_path_buf()?)
}

/// The branch that the repository in a folder has checked out. This only reads files.
pub(crate) fn branch(folder: &WorkerPath) -> Option<String> {
    Repository::locate(&folder.to_path_buf()?)?.current_branch()
}

pub(crate) fn changes(request: ReadChanges) -> Option<Changes> {
    let repository = repository(&request.folder)?;
    let paths = |paths: Vec<WorkerPath>| paths.iter().filter_map(WorkerPath::to_path_buf).collect::<Vec<PathBuf>>();
    let unsaved = Unsaved { files: paths(request.unsaved), staged: paths(request.unsaved_staged) };
    let changes = if request.by_stage {
        repository.status_records(true).map(|mut records| {
            unsaved.add_to_records(&mut records, &repository);
            ChangesByKind::Records(records)
        })
    } else {
        repository.status(true).map(|mut status| {
            unsaved.add_to_status(&mut status, &repository);
            ChangesByKind::Status(status)
        })
    };
    Some(Changes {
        changes: changes.map_err(|error| error.to_string()),
        prepared_message: repository.prepared_message(),
        commit_template: repository.commit_template(),
    })
}
