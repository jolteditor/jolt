// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/vcs-impl/src/com/intellij/openapi/vcs/VcsVFSListener.java.

//! What a command did to files, which version control may want to know.

use std::path::{Path, PathBuf};

use super::commands::{FileStep, moved};

/// `VcsVFSListener.StateProcessor`: the files made, deleted and moved by one command, with where they were before it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct FileEvents {
    pub created: Vec<PathBuf>,
    /// Files, and folders with all that was in them.
    pub deleted: Vec<PathBuf>,
    /// Files and folders, from where to where.
    pub moved: Vec<(PathBuf, PathBuf)>,
}

impl FileEvents {
    /// What doing the steps did.
    pub fn of(steps: &[FileStep]) -> Self {
        let mut events = Self::default();
        for step in steps {
            match step {
                FileStep::Create(path, _) | FileStep::Copy { to: path, .. } | FileStep::Make(path, _) => events.create(path),
                FileStep::Delete(path, _) => events.delete(path),
                FileStep::Rename { old, new } => events.relocate(old, new),
                FileStep::CreateFolder(_) | FileStep::Encoding(_) | FileStep::Write { .. } | FileStep::Executable(..) => {}
            }
        }
        events
    }

    /// What taking them back did, from the last to the first.
    pub fn of_undoing(steps: &[FileStep]) -> Self {
        let mut events = Self::default();
        for step in steps.iter().rev() {
            match step {
                FileStep::Create(path, _) | FileStep::Copy { to: path, .. } | FileStep::Make(path, _) => events.delete(path),
                FileStep::Delete(_, kept) => {
                    let files = kept.iter().flatten().filter(|kept| !kept.is_folder());
                    files.for_each(|kept| events.create(kept.path()));
                }
                FileStep::Rename { old, new } => events.relocate(new, old),
                FileStep::CreateFolder(_) | FileStep::Encoding(_) | FileStep::Write { .. } | FileStep::Executable(..) => {}
            }
        }
        events
    }

    pub fn is_empty(&self) -> bool {
        self.created.is_empty() && self.deleted.is_empty() && self.moved.is_empty()
    }

    fn create(&mut self, path: &Path) {
        self.created.push(path.to_owned());
    }

    fn delete(&mut self, path: &Path) {
        // What the command made or brought there itself was somewhere else before, or nowhere.
        let is_new = self.created.iter().chain(self.moved.iter().map(|(_, new)| new)).any(|new| new == path);
        self.created.retain(|created| !created.starts_with(path));
        let (gone, moved) = std::mem::take(&mut self.moved).into_iter().partition(|(_, new)| new.starts_with(path));
        self.moved = moved;
        self.deleted.extend(gone.into_iter().map(|(old, _)| old));
        if !is_new {
            self.deleted.push(path.to_owned());
        }
    }

    fn relocate(&mut self, old: &Path, new: &Path) {
        let mut is_known = false;
        for path in self.created.iter_mut().chain(self.moved.iter_mut().map(|(_, new)| new)) {
            is_known |= path == old;
            if let Some(now) = moved(path, old, new) {
                *path = now;
            }
        }
        if !is_known {
            self.moved.push((old.to_owned(), new.to_owned()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(path: &str) -> PathBuf {
        path.into()
    }

    #[test]
    fn follows_files_through_a_command() {
        let create = |at: &str| FileStep::Create(path(at), String::new());
        let rename = |old: &str, new: &str| FileStep::Rename { old: path(old), new: path(new) };
        let delete = |at: &str| FileStep::Delete(path(at), None);
        let events = |created: &[&str], deleted: &[&str], moved: &[(&str, &str)]| FileEvents {
            created: created.iter().map(|at| path(at)).collect(),
            deleted: deleted.iter().map(|at| path(at)).collect(),
            moved: moved.iter().map(|(old, new)| (path(old), path(new))).collect(),
        };
        assert_eq!(FileEvents::of(&[create("/a"), rename("/b", "/c")]), events(&["/a"], &[], &[("/b", "/c")]));
        assert_eq!(FileEvents::of(&[create("/a"), rename("/a", "/b")]), events(&["/b"], &[], &[]));
        assert_eq!(FileEvents::of(&[create("/d/a"), rename("/d", "/e")]), events(&["/e/a"], &[], &[("/d", "/e")]));
        assert_eq!(FileEvents::of(&[rename("/a", "/b"), rename("/b", "/c")]), events(&[], &[], &[("/a", "/c")]));
        assert_eq!(FileEvents::of(&[rename("/a", "/b"), delete("/b")]), events(&[], &["/a"], &[]));
        assert_eq!(FileEvents::of(&[create("/d/a"), delete("/d")]), events(&[], &["/d"], &[]));
        assert_eq!(FileEvents::of(&[create("/a"), delete("/a")]), FileEvents::default());
        // An overwritten file is deleted, too.
        assert_eq!(FileEvents::of(&[delete("/b"), rename("/a", "/b")]), events(&[], &["/b"], &[("/a", "/b")]));
        assert_eq!(FileEvents::of_undoing(&[create("/a"), rename("/b", "/c")]), events(&[], &["/a"], &[("/c", "/b")]));
    }
}
