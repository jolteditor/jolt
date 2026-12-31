// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/ChangesPreprocess.java
// - platform/vcs-impl/src/com/intellij/openapi/diff/impl/patch/IdeaTextPatchBuilder.java
// - platform/vcs-impl/src/com/intellij/openapi/diff/impl/patch/TextPatchBuilder.java
// - platform/vcs-impl/src/com/intellij/openapi/diff/impl/patch/formove/PathsVerifier.kt

//! What reverting or applying a commit's changes, or getting its files, does to the files there are now.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use jolt_diff::patch::{self, CONTEXT_LINES};
use jolt_diff::patch_applier::ApplyStatus;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::change_diff::{ChangeRequest, Revision};
use crate::create_patch::text_of;
use crate::editor_area::{ContentChange, Contents, FilePatch, Kinds};
use crate::git::Repository;
use crate::workers::ProjectWorker;

/// git's modes of files that aren't regular ones.
const LINK: &str = "120000";
const SUBMODULE: &str = "160000";
const EXECUTABLE: &str = "100755";

/// Of a change that moves a file and another one that deletes it, only the first (`preprocessChangesRemoveDeletedForDuplicateMoved`).
fn without_moved_deletions(changes: Vec<ChangeRequest>) -> Vec<ChangeRequest> {
    let mut left: Vec<ChangeRequest> = Vec::new();
    for change in changes {
        let path = change.before.as_ref().map(|(_, path)| path);
        let same = left.iter_mut().find(|left| path.is_some() && left.before.as_ref().map(|(_, path)| path) == path);
        match same {
            None => left.push(change),
            Some(same) if same.after.is_none() => *same = change,
            Some(_) => {}
        }
    }
    left
}

/// A file as a commit has it.
struct Version {
    path: MachinePathBuf,
    mode: String,
    bytes: Arc<[u8]>,
}

impl Version {
    fn contents(&self) -> Contents {
        if self.mode == LINK {
            Contents::Link(MachinePathBuf::from(String::from_utf8_lossy(&self.bytes).into_owned()))
        } else {
            Contents::File(self.bytes.clone())
        }
    }

    async fn text(&self, repository: &Repository) -> Option<String> {
        if self.mode == LINK { None } else { text_of(repository, &self.bytes, &self.path).await }
    }
}

/// Reads files of commits.
struct Reader<'a> {
    repository: &'a Repository,
    modes: HashMap<(String, MachinePathBuf), String>,
}

impl<'a> Reader<'a> {
    async fn new(repository: &'a Repository, files: Vec<&(Revision, MachinePathBuf)>) -> Result<Self, String> {
        let mut by_commit: HashMap<&str, Vec<MachinePathBuf>> = HashMap::new();
        for (revision, path) in files {
            if let Revision::Commit(hash) = revision {
                by_commit.entry(hash).or_default().push(path.clone());
            }
        }
        let mut modes = HashMap::new();
        for (hash, paths) in by_commit {
            let found = repository.file_modes(hash, &paths).await.map_err(|error| error.0)?;
            modes.extend(found.into_iter().map(|(path, mode)| ((hash.to_owned(), path), mode)));
        }
        Ok(Self { repository, modes })
    }

    /// None for a submodule, which is a folder.
    async fn read(&self, (revision, path): &(Revision, MachinePathBuf)) -> Result<Option<Version>, String> {
        let hash = match revision {
            Revision::Commit(hash) => hash,
            Revision::Staged | Revision::Local => return Err(format!("{} is not of a commit", path.display())),
        };
        let mode = self.modes.get(&(hash.clone(), path.clone())).cloned().unwrap_or_default();
        if mode == SUBMODULE {
            return Ok(None);
        }
        let bytes = self.repository.file_content(hash, path).await.map_err(|error| error.0)?;
        Ok(Some(Version { path: path.clone(), mode, bytes: bytes.into() }))
    }
}

/// `RevertCommittedStuffAbstractAction`'s patches: the changes, or their `reverse`.
pub(crate) async fn of_changes(
    repository: &Repository,
    changes: Vec<ChangeRequest>,
    reverse: bool,
    project: &MachinePath,
) -> Result<Vec<FilePatch>, String> {
    let changes = without_moved_deletions(changes);
    let project = Project::of(project, repository).await;
    let reader = Reader::new(repository, changes.iter().flat_map(|change| [&change.before, &change.after]).flatten().collect()).await?;
    let mut patches = Vec::new();
    for change in &changes {
        let sides = if reverse { [&change.after, &change.before] } else { [&change.before, &change.after] };
        let mut versions = [None, None];
        for (version, side) in versions.iter_mut().zip(sides) {
            if let Some(side) = side {
                *version = Some(reader.read(side).await?);
            }
        }
        if !versions.iter().any(|version| matches!(version, Some(None))) {
            let [before, after] = versions.map(Option::flatten);
            patches.extend(file_patch(repository, before, after, &project).await);
        }
    }
    Ok(patches)
}

/// `TextPatchBuilder.createPatch`. A file that is made comes just as git has it, with its mode, where IntelliJ writes the text of
/// one as it would any new file.
async fn file_patch(repository: &Repository, before: Option<Version>, after: Option<Version>, project: &Project<'_>) -> Option<FilePatch> {
    let path = |version: &Version| project.has(&version.path);
    let nothing = ContentChange::Lines { hunks: Vec::new(), versions: None };
    Some(match (before, after) {
        (None, None) => return None,
        (Some(before), None) => FilePatch { before: Some(path(&before)), after: None, change: nothing, executable: None },
        (None, Some(after)) => FilePatch {
            before: None,
            after: Some(path(&after)),
            change: ContentChange::Whole(after.contents()),
            executable: (after.mode == EXECUTABLE).then_some(true),
        },
        (Some(before), Some(after)) => {
            let is_same = before.bytes == after.bytes && (before.mode == LINK) == (after.mode == LINK);
            let texts = if is_same { (None, None) } else { (before.text(repository).await, after.text(repository).await) };
            let change = match texts {
                _ if is_same => nothing,
                (Some(old), Some(new)) => ContentChange::Lines {
                    hunks: patch::hunks(&old, &new, CONTEXT_LINES),
                    versions: Some([before.bytes.clone(), after.bytes.clone()]),
                },
                _ => ContentChange::Whole(after.contents()),
            };
            let executable = (before.mode != after.mode && after.mode != LINK).then_some(after.mode == EXECUTABLE);
            if is_same && before.path == after.path && executable.is_none() {
                return None;
            }
            FilePatch { before: Some(path(&before)), after: Some(path(&after)), change, executable }
        }
    })
}

/// A file that is to be as a commit has it (`GetVersionAction.FileRevisionProvider`).
#[derive(Clone, Debug)]
pub(crate) struct WantedVersion {
    pub path: MachinePathBuf,
    /// The commit and the file's path there; without one the file is to go.
    pub version: Option<(Revision, MachinePathBuf)>,
    /// Whether it is to go back to that path too (`FileRevisionContent.oldFilePath`).
    pub moves_back: bool,
}

impl WantedVersion {
    /// One that stays where it is.
    pub fn in_place(path: MachinePathBuf, version: Option<(Revision, MachinePathBuf)>) -> Self {
        Self { path, version, moves_back: false }
    }
}

/// What makes the files as they are wanted.
pub(crate) async fn of_versions(
    repository: &Repository,
    files: &[WantedVersion],
    project: &MachinePath,
    worker: &ProjectWorker,
) -> Result<Vec<FilePatch>, String> {
    let reader = Reader::new(repository, files.iter().filter_map(|file| file.version.as_ref()).collect()).await?;
    let project = Project::of(project, repository).await;
    let place = |WantedVersion { path, version, moves_back }: &WantedVersion| {
        let place = project.has(path);
        let target = version.as_ref().filter(|_| *moves_back).map(|(_, path)| project.has(path));
        (target.unwrap_or_else(|| place.clone()), place)
    };
    let places: Vec<_> = files.iter().map(place).collect();
    let kinds = Kinds::ask(worker, places.iter().flat_map(|(target, place)| [target.clone(), place.clone()]).collect()).await;
    let mut patches = Vec::new();
    for (WantedVersion { version, .. }, (target, place)) in files.iter().zip(places) {
        // A file isn't made over another: the patch then says so.
        let is_there = kinds.is_there(&place) || kinds.is_there(&target);
        let version = match version {
            Some(version) => Some(reader.read(version).await?),
            None => None,
        };
        match version {
            Some(None) => {}
            Some(Some(version)) => patches.push(FilePatch {
                before: is_there.then_some(place),
                after: Some(target),
                // What the file can be used for stays its own.
                executable: (!is_there && version.mode == EXECUTABLE).then_some(true),
                change: ContentChange::Whole(version.contents()),
            }),
            None if is_there => patches.push(FilePatch {
                before: Some(place),
                after: None,
                change: ContentChange::Lines { hunks: Vec::new(), versions: None },
                executable: None,
            }),
            None => {}
        }
    }
    Ok(patches)
}

/// A project, which may have been opened through a link: git tells the real path.
struct Project<'a> {
    folder: &'a MachinePath,
    real: Option<MachinePathBuf>,
}

impl<'a> Project<'a> {
    async fn of(folder: &'a MachinePath, repository: &Repository) -> Self {
        Self { folder, real: repository.real_path(folder).await }
    }

    /// The path as the project's files have it.
    fn has(&self, path: &MachinePath) -> MachinePathBuf {
        if path.starts_with(self.folder) {
            return path.to_owned();
        }
        let inside = self.real.as_ref().and_then(|real| path.strip_prefix(real).ok().map(|rest| self.folder.join(rest)));
        inside.unwrap_or_else(|| path.to_owned())
    }
}

/// What is in the way of a patch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Obstacle {
    Missing(MachinePathBuf),
    AlreadyThere(MachinePathBuf),
    /// It is reached through a symbolic link, by which it may be anywhere.
    BehindLink(MachinePathBuf),
}

/// The patches after the checks of `PathsVerifier.nonWriteActionPreCheck`.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Checked {
    pub ready: Vec<FilePatch>,
    /// Those that make a file where there is one already.
    pub overwriting: Vec<FilePatch>,
    pub failed: Vec<MachinePathBuf>,
    pub obstacles: Vec<Obstacle>,
    /// How many have nothing left to do.
    pub skipped: usize,
}

impl Checked {
    /// `PatchApplier.nonWriteActionPreCheck`; that all were skipped comes out as some of them, as in IntelliJ.
    pub fn status(&self) -> ApplyStatus {
        if !self.failed.is_empty() {
            ApplyStatus::Failure
        } else if self.skipped == 0 {
            ApplyStatus::Success
        } else if self.skipped == self.ready.len() {
            ApplyStatus::AlreadyApplied
        } else {
            ApplyStatus::Partial
        }
    }
}

/// `checkNoSymlink`: whether `path` or a folder on the way to it from one of the `roots` is a link.
fn is_behind_link(path: &MachinePath, roots: &[&MachinePath], kinds: &Kinds) -> bool {
    path.ancestors().take_while(|path| !roots.contains(path)).any(|path| kinds.is_link(path))
}

pub(crate) async fn check(patches: Vec<FilePatch>, roots: &[&MachinePath], worker: &ProjectWorker) -> Checked {
    let paths = patches.iter().flat_map(|patch| [&patch.before, &patch.after]).flatten();
    let paths: HashSet<&MachinePath> = paths.flat_map(|path| path.ancestors().take_while(|path| !roots.contains(path))).collect();
    let kinds = Kinds::ask(worker, paths.into_iter().map(MachinePath::to_owned).collect()).await;
    let is_there = |path: &MachinePath| kinds.is_there(path);
    // What goes makes room for others, which IntelliJ doesn't see.
    let gone: Vec<MachinePathBuf> = patches.iter().filter(|patch| patch.after.is_none()).filter_map(|patch| patch.before.clone()).collect();
    let is_taken = |path: &MachinePath| is_there(path) && !gone.iter().any(|gone| gone == path);
    let mut checked = Checked::default();
    for patch in patches {
        let is_only_moved = patch.leaves_content();
        let obstacle = match (&patch.before, &patch.after) {
            (Some(before), None) if !is_there(before) => {
                checked.skipped += 1;
                continue;
            }
            (Some(before), _) if !is_there(before) => Some(Obstacle::Missing(before.clone())),
            (Some(before), Some(after)) if before != after && is_taken(after) && !kinds.is_same_file(before, after) => {
                Some(Obstacle::AlreadyThere(after.clone()))
            }
            (before, after) => {
                let changed = before.as_deref().map(|before| if is_only_moved { before.parent().unwrap_or(before) } else { before });
                let target = after.as_deref().filter(|_| before != after);
                let behind = changed.into_iter().chain(target).find(|path| is_behind_link(path, roots, &kinds));
                behind.map(|_| Obstacle::BehindLink(patch.path().to_owned()))
            }
        };
        if let Some(obstacle) = obstacle {
            checked.obstacles.push(obstacle);
            checked.failed.push(patch.path().to_owned());
        } else if patch.before.is_none() && patch.after.as_deref().is_some_and(is_taken) {
            checked.overwriting.push(patch);
        } else {
            checked.ready.push(patch);
        }
    }
    checked
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patch(before: Option<&MachinePath>, after: Option<&MachinePath>, change: ContentChange) -> FilePatch {
        FilePatch { before: before.map(MachinePath::to_owned), after: after.map(MachinePath::to_owned), change, executable: None }
    }

    #[test]
    fn a_moved_file_is_not_deleted_too() {
        let side = |path: &str| Some((Revision::Commit("1".into()), MachinePathBuf::from(path)));
        let change = |before, after| ChangeRequest { before, after, ..Default::default() };
        let (moved, deleted) = (change(side("a"), side("b")), change(side("a"), None));
        let (new, other) = (change(None, side("c")), change(None, side("d")));
        let left = without_moved_deletions(vec![deleted.clone(), new.clone(), moved.clone(), other.clone(), deleted.clone()]);
        assert_eq!(left, [moved, new, other]);
        assert_eq!(without_moved_deletions(vec![deleted.clone(), deleted.clone()]), [deleted]);
    }

    #[gpui::test]
    fn checks_what_is_in_the_way(cx: &mut gpui::TestAppContext) {
        let root = std::env::temp_dir().join(format!("jolt-patch-checks-{}", std::process::id()));
        std::fs::create_dir_all(root.join("dir")).unwrap();
        let at = |path: &str| root.join(path);
        for file in ["here", "there", "dir/file"] {
            std::fs::write(at(file), file).unwrap();
        }
        let nothing = || ContentChange::Lines { hunks: Vec::new(), versions: None };
        let whole = || ContentChange::Whole(Contents::File(Vec::new().into()));
        let worker = cx.update(|cx| crate::workers::of_project(MachinePath::new(&root), cx));
        let run = |patches: &[FilePatch]| {
            let (patches, root, worker) = (patches.to_vec(), root.clone(), worker.clone());
            crate::test_support::wait(async move { check(patches, &[MachinePath::new(&root)], &worker).await }, cx)
        };
        let (here, there, none) = (at("here"), at("there"), at("none"));

        let changed = patch(Some(MachinePath::new(&none)), Some(MachinePath::new(&none)), whole());
        let checked = run(std::slice::from_ref(&changed));
        assert_eq!(
            (checked.obstacles.clone(), checked.failed.clone()),
            (vec![Obstacle::Missing(none.clone().into())], vec![none.clone().into()])
        );
        assert_eq!(checked.status(), ApplyStatus::Failure);

        // Nothing left to do, beside something else, two others and nothing at all.
        let (gone, made) = (patch(Some(MachinePath::new(&none)), None, nothing()), patch(None, Some(MachinePath::new(&none)), whole()));
        let other = patch(Some(MachinePath::new(&here)), Some(MachinePath::new(&here)), whole());
        assert_eq!(run(&[gone.clone(), made.clone()]).status(), ApplyStatus::AlreadyApplied);
        assert_eq!(run(&[gone.clone(), made.clone(), other]).status(), ApplyStatus::Partial);
        assert_eq!(run(&[gone]).status(), ApplyStatus::Partial);
        assert_eq!(run(&[made]).status(), ApplyStatus::Success);

        let moved = patch(Some(MachinePath::new(&here)), Some(MachinePath::new(&there)), nothing());
        assert_eq!(run(std::slice::from_ref(&moved)).obstacles, [Obstacle::AlreadyThere(there.clone().into())]);
        // The other makes room for it.
        let checked = run(&[moved, patch(Some(MachinePath::new(&there)), None, nothing())]);
        assert_eq!((checked.ready.len(), checked.obstacles.len()), (2, 0));
        let checked = run(&[patch(None, Some(MachinePath::new(&here)), whole())]);
        assert_eq!((checked.ready.len(), checked.overwriting.len()), (0, 1));

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("dir", at("link")).unwrap();
            std::os::unix::fs::symlink("here", at("dir/link")).unwrap();
            let (behind, link) = (at("link/file"), at("dir/link"));
            assert_eq!(
                run(&[patch(Some(MachinePath::new(&behind)), Some(MachinePath::new(&behind)), whole())]).obstacles,
                [Obstacle::BehindLink(behind.into())]
            );
            assert_eq!(
                run(&[patch(Some(MachinePath::new(&link)), Some(MachinePath::new(&link)), whole())]).obstacles,
                [Obstacle::BehindLink(link.clone().into())]
            );
            // The link itself can go.
            assert_eq!(run(&[patch(Some(MachinePath::new(&link)), None, nothing())]).ready.len(), 1);
        }
        std::fs::remove_dir_all(&root).unwrap();
    }
}
