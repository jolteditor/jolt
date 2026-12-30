// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/refactoring/copy/CopyFilesOrDirectoriesHandler.java
// - platform/lang-impl/src/com/intellij/refactoring/modplan/copy/ModPlanCopyRefactoring.kt
// - platform/diff-impl/src/com/intellij/openapi/diff/impl/dir/DirDiffTableModel.java

//! Copies files and folders, and compares folders.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::{fs, io};

use jolt_git::{Error, Progress};
use jolt_protocol::{CompareFolders, CopyFiles, FilesCopied, FilesToCopy, FolderDifference, FolderSide, PlanFileCopy, WorkerPath};

use crate::file_commands::{FileCommands, Step};
use crate::ignored::is_ignored;
use crate::{path_buf, path_bufs};

/// `PlanFileCopy`
pub fn plan(request: &PlanFileCopy) -> Result<Vec<WorkerPath>, Error> {
    let plan = CopyPlan::of(&request.files).map_err(Error)?;
    Ok(plan.existing().iter().map(|path| WorkerPath::of_this_computer(path)).collect())
}

/// `CopyFiles`
pub fn copy(request: &CopyFiles, commands: &FileCommands, progress: &Progress) -> FilesCopied {
    let mut plan = match CopyPlan::of(&request.files) {
        Ok(plan) => plan,
        Err(error) => return FilesCopied { error: Some(error), ..Default::default() },
    };
    plan.choose(&path_bufs(&request.overwritten));
    let mut steps = Vec::new();
    let error = plan.make(&mut steps, progress).err();
    FilesCopied { steps: steps.iter().map(Step::told).collect(), command: commands.add(steps), error }
}

/// What a copy makes (`ModPlanCopyRefactoring.CopyLayout`).
#[derive(Default)]
struct CopyPlan {
    /// The folders missing, each after the one it is in.
    folders: Vec<PathBuf>,
    /// Each file, from the first path to the second.
    files: Vec<(PathBuf, PathBuf)>,
}

impl CopyPlan {
    fn of(files: &FilesToCopy) -> Result<Self, String> {
        Self::new(&path_bufs(&files.paths), files.name.as_deref(), &path_buf(&files.target))
    }

    /// `askExistingFiles`: copies files and folders into `target`, a single one under a new `name`.
    fn new(paths: &[PathBuf], name: Option<&str>, target: &Path) -> Result<Self, String> {
        let mut plan = Self::default();
        let missing: Vec<_> = target.ancestors().take_while(|folder| !folder.exists()).map(Path::to_owned).collect();
        plan.folders.extend(missing.into_iter().rev());
        for path in paths {
            let name = name.map(std::ffi::OsStr::new).or(path.file_name()).unwrap_or_default();
            plan.add(path, target.join(name))?;
        }
        Ok(plan)
    }

    fn add(&mut self, from: &Path, to: PathBuf) -> Result<(), String> {
        let already_exists = |to: &Path| {
            let (name, parent) = (to.file_name().unwrap_or_default().to_string_lossy(), to.parent().unwrap_or(to));
            Err(format!("File '{name}' already exists in directory '{}'", parent.display()))
        };
        if !from.is_dir() {
            if !from.is_file() {
                log::info!("not a file to copy: {}", from.display());
                return Ok(());
            }
            if from == to || to.is_dir() {
                return already_exists(&to);
            }
            // Of several onto one path, the last one is made.
            match self.files.iter_mut().find(|(_, other)| *other == to) {
                Some(other) => other.0 = from.to_owned(),
                None => self.files.push((from.to_owned(), to)),
            }
            return Ok(());
        }
        // A link to a folder that it is in would go on forever.
        let is_loop =
            from.is_symlink() && matches!((dunce::canonicalize(from), from.parent()), (Ok(of), Some(parent)) if parent.starts_with(&of));
        if is_loop {
            return Ok(());
        }
        if !to.is_dir() {
            if to.exists() {
                return already_exists(&to);
            }
            if !self.folders.contains(&to) {
                self.folders.push(to.clone());
            }
        }
        // `PsiDirectory`'s files, then its folders.
        let mut children: Vec<_> =
            fs::read_dir(from).map_err(|error| error.to_string())?.filter_map(|child| Some(child.ok()?.path())).collect();
        children.sort_by_cached_key(|child| (child.is_dir(), child.clone()));
        for child in children {
            let name = child.file_name().unwrap_or_default();
            // The PSI has no folders that are ignored (`FileManagerImpl.findDirectory`).
            if child.is_dir() && is_ignored(&name.to_string_lossy()) {
                continue;
            }
            self.add(&child, to.join(name))?;
        }
        Ok(())
    }

    /// The files in the way.
    fn existing(&self) -> Vec<PathBuf> {
        self.files.iter().filter(|(_, to)| to.exists()).map(|(_, to)| to.clone()).collect()
    }

    /// Leaves out the files with others in the way that aren't `overwritten` (`findChosenCopies`).
    fn choose(&mut self, overwritten: &[PathBuf]) {
        self.files.retain(|(_, to)| !to.exists() || overwritten.contains(to));
    }

    /// Does it (`buildCopyPlan`), until it is cancelled. What has been done is in `steps` even if the rest can't be.
    fn make(&self, steps: &mut Vec<Step>, progress: &Progress) -> Result<(), String> {
        for folder in &self.folders {
            steps.push(Step::create_folder(folder)?);
        }
        for (from, to) in &self.files {
            if progress.is_cancelled() {
                break;
            }
            if to.exists() {
                steps.push(Step::make_room(to)?);
            }
            steps.push(Step::copy(from, to)?);
        }
        Ok(())
    }
}

/// `CompareFolders`
pub fn compare(request: &CompareFolders) -> Result<Vec<FolderDifference>, Error> {
    differences(&path_buf(&request.left), &path_buf(&request.right)).map_err(|error| Error(error.to_string()))
}

fn differences(left: &Path, right: &Path) -> io::Result<Vec<FolderDifference>> {
    fn walk(root: &Path, here: &Path, side: usize, files: &mut BTreeMap<PathBuf, [bool; 2]>) -> io::Result<()> {
        for item in fs::read_dir(here)? {
            let entry = item?;
            let p = entry.path();
            let name = entry.file_name();
            if name == ".git" {
                continue;
            }
            let ty = entry.file_type()?;
            if ty.is_dir() {
                walk(root, &p, side, files)?;
            } else if ty.is_file() {
                files.entry(p.strip_prefix(root).unwrap().to_owned()).or_default()[side] = true;
            }
        }
        Ok(())
    }
    let mut files = BTreeMap::new();
    walk(left, left, 0, &mut files)?;
    walk(right, right, 1, &mut files)?;
    let mut result = Vec::new();
    for (path, present) in files {
        let side = match present {
            [true, false] => FolderSide::Left,
            [false, true] => FolderSide::Right,
            _ if is_same(&left.join(&path), &right.join(&path))? => continue,
            _ => FolderSide::Both,
        };
        result.push(FolderDifference { path: path.display().to_string(), side });
    }
    Ok(result)
}

/// Whether two files have the same content.
fn is_same(a: &Path, b: &Path) -> io::Result<bool> {
    use io::{BufRead, BufReader};
    if a.metadata()?.len() != b.metadata()?.len() {
        return Ok(false);
    }
    let (mut a, mut b) = (BufReader::new(fs::File::open(a)?), BufReader::new(fs::File::open(b)?));
    loop {
        let (x, y) = (a.fill_buf()?, b.fill_buf()?);
        let n = x.len().min(y.len());
        if n == 0 {
            return Ok(x.is_empty() && y.is_empty());
        }
        if x[..n] != y[..n] {
            return Ok(false);
        }
        a.consume(n);
        b.consume(n);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_join_folders_and_know_the_files_in_the_way() {
        let dir = tempfile::tempdir().unwrap();
        let (a, target) = (dir.path().join("a"), dir.path().join("target"));
        fs::create_dir_all(a.join("sub")).unwrap();
        fs::create_dir_all(a.join(".git")).unwrap();
        fs::create_dir_all(target.join("a")).unwrap();
        fs::write(a.join("one"), "one").unwrap();
        fs::write(a.join("sub/two"), "two").unwrap();
        fs::write(target.join("a/one"), "other").unwrap();
        let plan = || CopyPlan::new(std::slice::from_ref(&a), None, &target).unwrap();
        let make = |plan: &CopyPlan| {
            let mut steps = Vec::new();
            plan.make(&mut steps, &Progress::default()).unwrap();
            steps.len()
        };
        let mut skipping = plan();
        assert_eq!(skipping.existing(), [target.join("a/one")]);
        assert_eq!(skipping.folders, [target.join("a/sub")]);
        skipping.choose(&[]);
        assert_eq!(skipping.files, [(a.join("sub/two"), target.join("a/sub/two"))]);
        assert_eq!(make(&skipping), 2);
        assert_eq!(fs::read(target.join("a/one")).unwrap(), b"other");
        assert!(!target.join("a/.git").exists());
        assert_eq!(differences(&a, &target.join("a")).unwrap().len(), 1);
        let mut overwriting = plan();
        overwriting.choose(&[target.join("a/one")]);
        assert_eq!(overwriting.files, [(a.join("one"), target.join("a/one"))]);
        assert_eq!(make(&overwriting), 2);
        assert_eq!(fs::read(target.join("a/one")).unwrap(), b"one");
    }

    #[test]
    fn copies_onto_themselves_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        fs::create_dir_all(path("a")).unwrap();
        fs::create_dir_all(path("b")).unwrap();
        for name in ["a/x", "b/x"] {
            fs::write(path(name), name).unwrap();
        }
        let plan = |paths: &[PathBuf], name, target: &str| CopyPlan::new(paths, name, &path(target));
        let refused = format!("File 'x' already exists in directory '{}'", path("a").display());
        assert_eq!(plan(&[path("a/x")], None, "a").err(), Some(refused));
        assert_eq!(plan(&[path("a/x")], Some("y"), "a").unwrap().files, [(path("a/x"), path("a/y"))]);
        // A file where a folder would go, and the other way around.
        fs::write(path("b/a"), "").unwrap();
        assert!(plan(&[path("a")], None, "b").is_err() && plan(&[path("a/x")], Some("b"), "").is_err());
        // Of two onto one path the last is made, in folders that are missing.
        let both = plan(&[path("a/x"), path("b/x")], None, "new/one").unwrap();
        assert_eq!(both.files, [(path("b/x"), path("new/one/x"))]);
        assert_eq!(both.folders, [path("new"), path("new/one")]);
    }
}
