// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/VcsVFSListener.java
// - plugins/git4idea/backend/src/vfs/GitVFSListener.java

//! What git has to know of the files that commands in Jolt created, deleted and moved. Which of them it is told of is for the user
//! to say.

use std::path::{Path, PathBuf};

use jolt_git::Repository;
use jolt_protocol::{FindGitFileChanges, GitFile, GitFileChanges, GitMovedFile, MovedPath, TellGitOfFiles};

use crate::path_buf;

/// `Project.DIRECTORY_STORE_FOLDER`.
const CONFIGURATION: &str = ".idea";

/// How many paths one git command gets at most (`VcsFileUtil.chunkPaths` goes by their length).
const MOST_PATHS: usize = 500;

/// A file or folder of a repository, by its path from there.
#[derive(Clone)]
struct RepositoryFile {
    repository: Repository,
    path: PathBuf,
}

impl RepositoryFile {
    /// One under the project's version control: of its repository, or of one in the project.
    fn find(project: &Path, own: Option<&Repository>, path: &Path) -> Option<Self> {
        let repository = Repository::discover(path.parent()?)?;
        let is_mapped = path.starts_with(project) || own.is_some_and(|own| own.root() == repository.root());
        let relative = relative_path(path, repository.root())?;
        is_mapped.then_some(Self { repository, path: relative })
    }

    fn full_path(&self) -> PathBuf {
        self.repository.root().join(&self.path)
    }

    /// The tracked files that it is or has in it.
    fn tracked(&self) -> Vec<PathBuf> {
        self.repository.tracked_files(&self.path).unwrap_or_else(|error| {
            log::error!("cannot list what git tracks of {}: {error}", self.path.display());
            Vec::new()
        })
    }
}

/// The path from a repository's folder, whose own path git resolved, where `path` may go through a link to it.
fn relative_path(path: &Path, root: &Path) -> Option<PathBuf> {
    if let Ok(relative) = path.strip_prefix(root) {
        return Some(relative.to_owned());
    }
    let (folder, real) = path.ancestors().skip(1).find_map(|folder| Some((folder, dunce::canonicalize(folder).ok()?)))?;
    real.join(path.strip_prefix(folder).ok()?).strip_prefix(root).ok().map(Path::to_owned)
}

/// `GitUtil.sortFilePathsByGitRoot`.
fn by_repository(files: Vec<RepositoryFile>) -> Vec<(Repository, Vec<PathBuf>)> {
    let mut sorted: Vec<(Repository, Vec<PathBuf>)> = Vec::new();
    for RepositoryFile { repository, path } in files {
        match sorted.iter_mut().find(|(known, _)| known.root() == repository.root()) {
            Some((_, paths)) => paths.push(path),
            None => sorted.push((repository, vec![path])),
        }
    }
    sorted
}

/// Leaves the files that git neither tracks nor ignores (`GitVFSListener.executeAdd`).
fn untracked(files: Vec<RepositoryFile>) -> Vec<RepositoryFile> {
    let left = std::cell::RefCell::new(Vec::new());
    in_each(files, |repository, paths| {
        let untracked = repository.untracked_files(paths)?;
        let kept = paths.iter().filter(|path| untracked.contains(*path));
        left.borrow_mut().extend(kept.map(|path| RepositoryFile { repository: repository.clone(), path: path.clone() }));
        Ok(())
    });
    left.into_inner()
}

/// Has git do something in each repository; what fails is only logged, as IntelliJ's console has it.
fn in_each(files: Vec<RepositoryFile>, run: impl Fn(&Repository, &[PathBuf]) -> jolt_git::Result<()>) {
    for (repository, paths) in by_repository(files) {
        for paths in paths.chunks(MOST_PATHS) {
            run(&repository, paths).unwrap_or_else(|error| log::error!("git in {}: {error}", repository.root().display()));
        }
    }
}

/// What there is to tell git.
#[derive(Default)]
struct Pending {
    added: Vec<RepositoryFile>,
    deleted: Vec<RepositoryFile>,
    /// Tracked files, from where to where.
    moved: Vec<(RepositoryFile, RepositoryFile)>,
    /// Those of which only the case of the path changed, where that is no other file.
    changed_case: Vec<(RepositoryFile, RepositoryFile)>,
}

impl Pending {
    fn told(self) -> GitFileChanges {
        let file = |RepositoryFile { repository, path }| GitFile { repository: repository.root().to_owned(), path };
        let files = |files: Vec<RepositoryFile>| files.into_iter().map(file).collect();
        let moves = |moves: Vec<(RepositoryFile, RepositoryFile)>| {
            moves.into_iter().map(|(from, to)| GitMovedFile { from: file(from), to: file(to) }).collect()
        };
        GitFileChanges {
            added: files(self.added),
            deleted: files(self.deleted),
            moved: moves(self.moved),
            changed_case: moves(self.changed_case),
        }
    }
}

/// `StateProcessor.processAfterEvents` and `executePendingTasks`. What git knew of a file before the command its index tells still.
pub(crate) fn find(request: &FindGitFileChanges) -> GitFileChanges {
    let project = &path_buf(&request.folder);
    let own = Repository::discover(project);
    let find = |path: &Path| RepositoryFile::find(project, own.as_ref(), path);
    let mut created: Vec<PathBuf> = request.created.iter().map(path_buf).collect();
    let mut deleted: Vec<PathBuf> = request.deleted.iter().map(path_buf).collect();
    let moved: Vec<(PathBuf, PathBuf)> = request.moved.iter().map(|MovedPath { from, to }| (path_buf(from), path_buf(to))).collect();
    // `doNotDeleteAddedCopiedOrMovedFiles`: they were overwritten.
    deleted.retain(|path| !created.contains(path) && !moved.iter().any(|(_, new)| new == path));
    let mut pending = Pending::default();
    for (old, new) in moved {
        let Some(source) = find(&old) else {
            // It came from outside.
            created.extend(new.is_file().then_some(new));
            continue;
        };
        let tracked = source.tracked();
        let Some(target) = find(&new) else {
            pending.deleted.extend((!tracked.is_empty()).then_some(source));
            continue;
        };
        for path in tracked {
            let rest = path.strip_prefix(&source.path).unwrap_or(Path::new("")).to_owned();
            let at = |folder: &Path| if rest.as_os_str().is_empty() { folder.to_owned() } else { folder.join(&rest) };
            let to = RepositoryFile { repository: target.repository.clone(), path: at(&target.path) };
            let from = RepositoryFile { repository: source.repository.clone(), path };
            // `checkMovedAddedSourceBack`: another file is where it was.
            if let Some(index) = created.iter().position(|created| *created == at(&old)) {
                created.remove(index);
                pending.added.push(to);
            } else if is_same_file(&from.full_path(), &to.full_path()) {
                pending.changed_case.push((from, to));
            } else {
                pending.moved.push((from, to));
            }
        }
    }
    // `ProjectConfigurationFilesProcessorImpl` has a notification for them.
    let configuration = project.join(CONFIGURATION);
    let created = created.iter().filter(|path| !path.starts_with(&configuration));
    pending.added.extend(created.filter_map(|path| find(path)));
    pending.added = untracked(std::mem::take(&mut pending.added));
    pending.deleted.extend(deleted.iter().filter_map(|path| find(path)).filter(|file| !file.tracked().is_empty()));
    pending.told()
}

/// `executeAdd`, `executeDelete` and `executeForceMove`.
pub(crate) fn tell(request: &TellGitOfFiles) -> bool {
    // The repository of a file as Jolt named it, if git may run there.
    let known = |GitFile { repository, path }: &GitFile| {
        let repository = Repository::discover(repository).filter(|found| found.root() == repository)?;
        Some(RepositoryFile { repository, path: path.clone() })
    };
    let files = |files: &[GitFile]| files.iter().filter_map(known).collect::<Vec<_>>();
    // With the staging area the text is left to be staged (`executeAddingToIndex`).
    in_each(
        files(&request.added),
        |repository, paths| if request.as_empty { repository.add_as_empty(paths) } else { repository.add(paths) },
    );
    in_each(files(&request.deleted), |repository, paths| repository.remove_from_index(paths, true));
    for GitMovedFile { from, to } in &request.changed_case {
        in_each(files(std::slice::from_ref(from)), |repository, old| repository.record_case_change(&old[0], &to.path));
    }
    true
}

fn is_same_file(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        matches!((std::fs::metadata(a), std::fs::metadata(b)), (Ok(a), Ok(b)) if a.dev() == b.dev() && a.ino() == b.ino())
    }
    #[cfg(not(unix))]
    {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use jolt_protocol::MachinePath;

    use super::*;

    fn find_in(project: &Path, created: Vec<PathBuf>, deleted: Vec<PathBuf>, moved: Vec<(PathBuf, PathBuf)>) -> GitFileChanges {
        let at = |path: &Path| MachinePath::local(path).on_machine().clone();
        let all = |paths: Vec<PathBuf>| paths.iter().map(|path| at(path)).collect();
        let moved = moved.iter().map(|(from, to)| MovedPath { from: at(from), to: at(to) }).collect();
        find(&FindGitFileChanges { folder: at(project), created: all(created), deleted: all(deleted), moved })
    }

    #[test]
    fn finds_what_to_tell_git() {
        let project = std::env::temp_dir().join(format!("jolt-vcs-listener-{}", std::process::id()));
        fs::create_dir_all(project.join("dir")).unwrap();
        fs::create_dir_all(project.join(CONFIGURATION)).unwrap();
        let project = dunce::canonicalize(&project).unwrap();
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git").current_dir(&project).args(args).output().unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
            String::from_utf8_lossy(&output.stdout).into_owned()
        };
        let at = |path: &str| project.join(path);
        let write = |path: &str| fs::write(project.join(path), path).unwrap();
        git(&["init", "-q", "-b", "main"]);
        [".gitignore", "a.txt", "b.txt", "case.txt", "dir/one", "dir/two", "gone.txt"].into_iter().for_each(write);
        fs::write(at(".gitignore"), "*.log").unwrap();
        git(&["add", "-A"]);
        let find = |created: &[&str], deleted: &[&str], moved: &[(&str, &str)]| {
            let all = |paths: &[&str]| paths.iter().map(|path| at(path)).collect();
            let moved = moved.iter().map(|(old, new)| (at(old), at(new))).collect();
            find_in(&project, all(created), all(deleted), moved)
        };
        let paths = |files: &[GitFile]| files.iter().map(|file| file.path.to_string_lossy().replace('\\', "/")).collect::<Vec<_>>();
        let pairs = |moved: &[GitMovedFile]| {
            let (old, new): (Vec<_>, Vec<_>) = moved.iter().cloned().map(|GitMovedFile { from, to }| (from, to)).unzip();
            paths(&old).into_iter().zip(paths(&new)).collect::<Vec<_>>()
        };
        let pair = |old: &str, new: &str| (old.to_owned(), new.to_owned());

        // Neither ignored files nor the project's settings, nor what git has already.
        ["new.txt", "new.log", ".idea/new.xml"].into_iter().for_each(write);
        let pending = find(&["new.txt", "new.log", ".idea/new.xml", "a.txt"], &["a.txt", "gone.txt", "never.txt"], &[]);
        assert_eq!(paths(&pending.added), ["new.txt"]);
        assert_eq!(paths(&pending.deleted), ["gone.txt"]);

        // A folder with a file that git doesn't know, and one moved over another.
        write("dir/new");
        fs::rename(at("dir"), at("moved")).unwrap();
        fs::rename(at("a.txt"), at("b.txt")).unwrap();
        let pending = find(&[], &["b.txt"], &[("dir", "moved"), ("a.txt", "b.txt"), ("new.txt", "old.txt")]);
        assert_eq!(pairs(&pending.moved), [pair("dir/one", "moved/one"), pair("dir/two", "moved/two"), pair("a.txt", "b.txt")]);
        assert!(pending.added.is_empty() && pending.deleted.is_empty());

        // Another file is where the moved one was.
        fs::rename(at("b.txt"), at("c.txt")).unwrap();
        write("b.txt");
        let pending = find(&["b.txt"], &[], &[("b.txt", "c.txt")]);
        assert_eq!((paths(&pending.added), pending.moved.len()), (vec!["c.txt".to_owned()], 0));

        // Out of the project, and into it.
        let outside = project.with_extension("outside");
        fs::rename(at("c.txt"), &outside).unwrap();
        let moved = vec![(at("b.txt"), outside.clone())];
        let pending = find_in(&project, Vec::new(), Vec::new(), moved);
        assert_eq!(paths(&pending.deleted), ["b.txt"]);
        fs::rename(&outside, at("back.txt")).unwrap();
        let moved = vec![(outside, at("back.txt"))];
        assert_eq!(paths(&find_in(&project, Vec::new(), Vec::new(), moved).added), ["back.txt"]);

        // Only the case changed: git needs another command where these are one file.
        fs::rename(at("case.txt"), at("CASE.txt")).unwrap();
        let pending = find(&[], &[], &[("case.txt", "CASE.txt")]);
        let ignores_case = at("case.txt").exists();
        assert_eq!(pairs(if ignores_case { &pending.changed_case } else { &pending.moved }), [pair("case.txt", "CASE.txt")]);
        if ignores_case {
            let folder = MachinePath::local(&project).on_machine().clone();
            let (added, deleted) = Default::default();
            tell(&TellGitOfFiles { folder, added, as_empty: false, deleted, changed_case: pending.changed_case });
            assert!(git(&["ls-files"]).lines().any(|path| path == "CASE.txt"));
        }

        #[cfg(unix)]
        {
            let link = project.with_extension("link");
            std::os::unix::fs::symlink(&project, &link).unwrap();
            let changes = find_in(&link, vec![link.join("back.txt")], vec![link.join("moved/gone/one")], Vec::new());
            assert_eq!(paths(&changes.added), ["back.txt"]);
            assert_eq!(relative_path(&link.join("no/such/file"), &project), Some("no/such/file".into()));
            fs::remove_file(&link).ok();
        }
        fs::remove_dir_all(&project).ok();
    }
}
