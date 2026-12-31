// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/trustedProjects/TrustedProjects.kt
// - platform/platform-impl/src/com/intellij/ide/impl/TrustedPaths.kt
// - platform/platform-impl/src/com/intellij/ide/impl/TrustedPathsSettings.kt

//! What the user has said about whether they trust folders. Jolt keeps it, and a worker is told what is about its computer.

use std::collections::{BTreeMap, BTreeSet};

use crate::machine_path::{Machine, MachinePath, MachinePathBuf};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrustedFolders {
    /// The answers given for projects, by their folders.
    pub projects: BTreeMap<MachinePathBuf, bool>,
    /// The folders whose projects are all trusted.
    pub locations: Vec<MachinePathBuf>,
    /// The repositories whose worktrees are all trusted, by the folders that those share. Jolt's own, as is that a worktree isn't trusted
    /// with the folder it is in.
    pub worktrees: BTreeSet<MachinePathBuf>,
}

/// A worktree beside a repository's own folder: the folder that all of the repository's worktrees share, unless that doesn't know it.
pub type SharedFolder = Option<MachinePathBuf>;

impl TrustedFolders {
    /// `getProjectTrustedState`: the answer for the project or the nearest folder above it that has one, then whether it is in a trusted
    /// location. A worktree can have anyone's branch, so what is above it doesn't tell. `worktree` tells whether a folder is one. `None`
    /// if the user hasn't said.
    pub fn state(&self, path: &MachinePath, worktree: impl Fn(&MachinePath) -> Option<SharedFolder>) -> Option<bool> {
        for folder in path.ancestors() {
            if let Some(trusted) = self.projects.get(folder) {
                return Some(*trusted);
            }
            if let Some(shared) = worktree(folder) {
                if self.has_worktrees_of(shared.as_deref()) {
                    return Some(true);
                }
                break;
            }
        }
        self.is_in_location(path).then_some(true)
    }

    pub fn is_in_location(&self, path: &MachinePath) -> bool {
        self.locations.iter().any(|location| path.starts_with(location))
    }

    /// Whether every worktree of a repository is trusted.
    pub fn has_worktrees_of(&self, shared: Option<&MachinePath>) -> bool {
        shared.is_some_and(|shared| self.worktrees.contains(shared))
    }

    /// What is about the folders of one computer.
    pub fn on(&self, machine: &Machine) -> Self {
        let is_there = |path: &&MachinePathBuf| path.machine() == *machine;
        Self {
            projects: self.projects.iter().filter(|(path, _)| is_there(path)).map(|(path, trusted)| (path.clone(), *trusted)).collect(),
            locations: self.locations.iter().filter(is_there).cloned().collect(),
            worktrees: self.worktrees.iter().filter(is_there).cloned().collect(),
        }
    }
}
