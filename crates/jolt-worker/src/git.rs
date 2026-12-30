//! Git.

use std::collections::HashMap;
use std::path::PathBuf;

use jolt_git::{Error, Ref, RefKind, Repository};
use jolt_protocol::{GitChanges, GitChangesByKind, GitHead, GitRefs, LocalGitBranch, ReadGitChanges, WorkerPath};

use crate::unsaved::Unsaved;

/// The repository that a project's folder is in, if the project is trusted.
pub(crate) fn repository(folder: &WorkerPath) -> Option<Repository> {
    Repository::discover(&folder.to_path_buf()?)
}

/// What a repository has checked out.
pub(crate) fn head(repository: &Repository) -> GitHead {
    let (commit, branch) = (repository.head(), repository.current_branch());
    GitHead { commit, branch, rebased_branch: repository.rebased_branch(), state: repository.state() }
}

/// The same for what changes something, whose user is told why there is none.
pub(crate) fn changeable(folder: &WorkerPath) -> Result<Repository, Error> {
    repository(folder).ok_or_else(|| Error(format!("{folder} has no repository that Git may change")))
}

pub(crate) fn refs(folder: &WorkerPath) -> Option<GitRefs> {
    let repository = repository(folder)?;
    let remotes = repository.remotes().unwrap_or_default();
    let in_out = repository.in_out_counts();
    let others = repository.worktrees().into_iter().filter(|worktree| worktree.path != repository.root());
    let elsewhere: HashMap<String, PathBuf> = others.filter_map(|worktree| Some((worktree.branch?, worktree.path))).collect();
    let mut refs = GitRefs {
        current: repository.current_branch(),
        head: repository.head(),
        has_remotes: !remotes.is_empty(),
        default_branch: repository.default_branch(),
        ..GitRefs::default()
    };
    for Ref { name, kind, upstream, .. } in repository.refs().unwrap_or_default() {
        match kind {
            RefKind::LocalBranch => {
                let (incoming, outgoing) = in_out.get(&name).copied().unwrap_or_default();
                let worktree = elsewhere.get(&name).map(|folder| WorkerPath::of_this_computer(folder));
                refs.locals.push(LocalGitBranch { upstream: upstream.map(|(_, name)| name), incoming, outgoing, worktree, name });
            }
            // What the remote has checked out has the remote's name.
            RefKind::RemoteBranch if remotes.contains(&name) => {}
            RefKind::RemoteBranch => refs.remotes.push(name),
            RefKind::Tag => refs.tags.push(name),
        }
    }
    refs.recent = repository.recent_checkouts(|name| refs.locals.iter().any(|local| local.name == name));
    Some(refs)
}

/// The branch that the repository in a folder has checked out. This only reads files.
pub(crate) fn branch(folder: &WorkerPath) -> Option<String> {
    Repository::locate(&folder.to_path_buf()?)?.current_branch()
}

pub(crate) fn changes(request: ReadGitChanges) -> Option<GitChanges> {
    let repository = repository(&request.folder)?;
    let paths = |paths: Vec<WorkerPath>| paths.iter().filter_map(WorkerPath::to_path_buf).collect::<Vec<PathBuf>>();
    let unsaved = Unsaved { files: paths(request.unsaved), staged: paths(request.unsaved_staged) };
    let changes = if request.by_stage {
        repository.status_records(true).map(|mut records| {
            unsaved.add_to_records(&mut records, &repository);
            GitChangesByKind::Records(records)
        })
    } else {
        repository.status(true).map(|mut status| {
            unsaved.add_to_status(&mut status, &repository);
            GitChangesByKind::Status(status)
        })
    };
    Some(GitChanges {
        changes: changes.map_err(|error| error.to_string()),
        prepared_message: repository.prepared_message(),
        commit_template: repository.commit_template(),
        head: repository.head(),
    })
}
