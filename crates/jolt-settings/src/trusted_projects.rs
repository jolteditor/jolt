// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/trustedProjects/TrustedProjects.kt
// - platform/platform-impl/src/com/intellij/ide/impl/TrustedPaths.kt
// - platform/platform-impl/src/com/intellij/ide/impl/TrustedPathsSettings.kt

//! Which projects the user trusts: what runs code from a project's folder (Git with the
//! repository's configuration, language servers) runs only in a trusted one. The answers are kept
//! in `trusted-paths.json` in the configuration directory (`trusted-paths.xml`), and can be read
//! from any thread.

use std::collections::BTreeSet;
use std::sync::RwLock;

use gpui::{App, BorrowAppContext as _};
use jolt_util::machine_path::{Machine, MachinePath, MachinePathBuf};
use jolt_util::trusted_folders::SharedFolder;
use jolt_util::trusted_folders::TrustedFolders;
use serde_json::{Value, json};

/// `ThreeState`, as `getProjectTrustedState` gives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrustedState {
    Yes,
    No,
    /// The user hasn't said.
    Unsure,
}

/// `TrustedPaths` and `TrustedPathsSettings`.
#[derive(Clone, Debug, Default, PartialEq)]
struct TrustedPaths {
    folders: TrustedFolders,
    /// The projects that the user was asked about. Jolt's own: they can leave the question open.
    asked: BTreeSet<MachinePathBuf>,
}

impl TrustedPaths {
    fn from_json(value: &Value) -> Self {
        let projects = value["projects"].as_object().into_iter().flatten();
        let folders = |key: &str| value[key].as_array().into_iter().flatten().filter_map(Value::as_str).map(MachinePathBuf::from);
        Self {
            folders: TrustedFolders {
                projects: projects.filter_map(|(path, trusted)| Some((MachinePathBuf::from(path), trusted.as_bool()?))).collect(),
                locations: folders("locations").collect(),
                worktrees: folders("worktrees").collect(),
            },
            asked: folders("asked").collect(),
        }
    }

    fn to_json(&self) -> Value {
        let projects: serde_json::Map<String, Value> =
            self.folders.projects.iter().map(|(path, trusted)| (path.to_stored().into_owned(), json!(trusted))).collect();
        let list = |folders: &mut dyn Iterator<Item = &MachinePathBuf>| folders.map(|path| path.to_stored()).collect::<Value>();
        json!({
            "projects": projects,
            "locations": list(&mut self.folders.locations.iter()),
            "worktrees": list(&mut self.folders.worktrees.iter()),
            "asked": list(&mut self.asked.iter()),
        })
    }

    /// `getProjectTrustedState`.
    fn state(&self, path: &MachinePath) -> TrustedState {
        match self.folders.state(path, crate::worktrees::shared_by) {
            Some(true) => TrustedState::Yes,
            Some(false) => TrustedState::No,
            None => TrustedState::Unsure,
        }
    }

    /// Whether every worktree of the repository whose worktrees share the folder is trusted.
    fn is_one_of_all(&self, shared: &SharedFolder) -> bool {
        self.folders.has_worktrees_of(shared.as_deref())
    }
}

/// The answers, once [`init`] has read them. Before that every project is trusted, as in a
/// headless IDE (`isTrustedCheckDisabled`): tests run without them.
static PATHS: RwLock<Option<TrustedPaths>> = RwLock::new(None);

/// Told when a project becomes trusted or untrusted (`TrustedProjectsListener`), through
/// `observe_global`.
#[derive(Default)]
pub struct TrustChanged;

impl gpui::Global for TrustChanged {}

fn file() -> Option<std::path::PathBuf> {
    Some(crate::config_dir()?.join("trusted-paths.json"))
}

/// Reads the answers given in earlier runs. With `JOLT_TRUST_ALL_PROJECTS=1` every project is
/// trusted and nothing is asked or recorded (`idea.trust.all.projects`).
pub fn init(cx: &mut App) {
    cx.set_global(TrustChanged);
    if std::env::var("JOLT_TRUST_ALL_PROJECTS").as_deref() == Ok("1") {
        return;
    }
    let read = file().and_then(|path| std::fs::read_to_string(path).ok());
    let paths = read.map(|text| match serde_json::from_str(&text) {
        Ok(value) => TrustedPaths::from_json(&value),
        Err(error) => {
            log::warn!("cannot read the trusted projects: {error}");
            TrustedPaths::default()
        }
    });
    *PATHS.write().unwrap_or_else(|e| e.into_inner()) = Some(paths.unwrap_or_default());
}

/// Whether it is about scratch files: those are the user's own.
fn is_scratch(path: &MachinePath) -> bool {
    crate::scratch_folder().is_some_and(|scratches| path.starts_with(scratches))
}

/// What the user has said about the folders of a computer, for its worker. `None` if every folder is trusted.
pub fn on_machine(machine: &Machine) -> Option<TrustedFolders> {
    let mut folders = PATHS.read().unwrap_or_else(|e| e.into_inner()).as_ref()?.folders.clone();
    // Scratch files are in no repository, even if the user keeps the settings in one.
    folders.projects.extend(crate::scratch_folder().map(|scratches| (scratches.into(), false)));
    Some(folders.on(machine))
}

/// `getProjectTrustedState`.
pub fn state(path: &MachinePath) -> TrustedState {
    if is_scratch(path) {
        return TrustedState::Yes;
    }
    PATHS.read().unwrap_or_else(|e| e.into_inner()).as_ref().map_or(TrustedState::Yes, |paths| paths.state(path))
}

/// `isProjectTrusted`, for a project or a file in it.
pub fn is_trusted(path: &MachinePath) -> bool {
    state(path) == TrustedState::Yes
}

/// Whether the user hasn't said if they trust the project at `path`, and hasn't been asked.
pub fn is_new(path: &MachinePath) -> bool {
    let paths = PATHS.read().unwrap_or_else(|e| e.into_inner());
    let is_new = |paths: &TrustedPaths| paths.state(path) == TrustedState::Unsure && !paths.asked.contains(path);
    paths.as_ref().is_some_and(is_new) && !is_scratch(path)
}

/// The user is asked about the project at `path`, which happens by itself only once.
pub fn set_asked(path: &MachinePath, cx: &mut App) {
    change(cx, |paths| _ = paths.asked.insert(path.to_owned()));
}

/// `setProjectTrusted`: records the user's answer for the project at `path`.
pub fn set_trusted(path: &MachinePath, trusted: bool, cx: &mut App) {
    change(cx, |paths| {
        paths.folders.projects.insert(path.to_owned(), trusted);
        paths.asked.remove(path);
    });
}

/// What a server told of its worktrees may change which are trusted.
pub fn worktrees_told(cx: &mut App) {
    cx.update_default_global::<TrustChanged, _>(|_, _| {});
}

/// The project at `path` opens: one in a trusted folder stays trusted without that (`confirmOpeningOrLinkingUntrustedProject`). A
/// worktree that is trusted as all of its repository are is so only as long as those.
pub fn opened(path: &MachinePath, cx: &mut App) {
    let is_one_of_all = |paths: &TrustedPaths| {
        !paths.folders.projects.contains_key(path) && crate::worktrees::shared_by(path).is_some_and(|shared| paths.is_one_of_all(&shared))
    };
    let is_one_of_all = PATHS.read().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(is_one_of_all);
    if is_trusted(path) && !is_one_of_all && !is_scratch(path) {
        set_trusted(path, true, cx);
    }
}

/// Trusts every worktree of the repository whose worktrees share the folder `shared`, or no longer. Those that the user was asked
/// about keep their answers.
pub fn set_worktrees_trusted(shared: &MachinePath, trusted: bool, cx: &mut App) {
    change(cx, |paths| {
        if trusted {
            paths.folders.worktrees.insert(shared.to_owned());
        } else {
            paths.folders.worktrees.remove(shared);
        }
    });
}

/// Whether every worktree of the repository whose worktrees share the folder `shared` is trusted.
pub fn trusts_worktrees(shared: &MachinePath) -> bool {
    PATHS.read().unwrap_or_else(|e| e.into_inner()).as_ref().is_none_or(|paths| paths.folders.worktrees.contains(shared))
}

/// Whether a new worktree in `folder` is trusted without an answer of its own. The repository's worktrees share the folder `shared`.
pub fn trusts_new_worktree(folder: &MachinePath, shared: &MachinePath) -> bool {
    let paths = PATHS.read().unwrap_or_else(|e| e.into_inner());
    paths.as_ref().is_none_or(|paths| paths.folders.worktrees.contains(shared) || paths.folders.is_in_location(folder))
}

/// A worktree was made in `folder`: what was answered about another one that was there isn't about it.
pub fn worktree_made(folder: &MachinePath, trusted: bool, cx: &mut App) {
    change(cx, |paths| {
        if trusted {
            paths.folders.projects.insert(folder.to_owned(), true);
        } else {
            paths.folders.projects.remove(folder);
        }
        paths.asked.remove(folder);
    });
}

/// `TrustedPathsSettings.addTrustedPath`: trusts every project under `path`.
pub fn add_location(path: &MachinePath, cx: &mut App) {
    change(cx, |paths| {
        if !paths.folders.locations.iter().any(|location| location == path) {
            paths.folders.locations.push(path.to_owned());
        }
    });
}

fn change(cx: &mut App, update: impl FnOnce(&mut TrustedPaths)) {
    let changed = {
        let mut guard = PATHS.write().unwrap_or_else(|e| e.into_inner());
        let Some(paths) = guard.as_mut() else { return };
        let before = paths.clone();
        update(paths);
        (before != *paths).then(|| paths.to_json())
    };
    let Some(json) = changed else { return };
    if let Some(path) = file() {
        let text = serde_json::to_string_pretty(&json).unwrap_or_default();
        let result = path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&path, text));
        if let Err(error) = result {
            log::error!("cannot save the trusted projects to {}: {error}", path.display());
        }
    }
    cx.update_default_global::<TrustChanged, _>(|_, _| {});
}

/// `isProjectLocationOfferedForTrust`: whether the question offers to trust every project in the
/// folder `project` is in, given back then; not for one in Jolt's own configuration directory.
pub fn offered_location(project: &MachinePath) -> Option<&MachinePath> {
    let parent = project.parent()?;
    (!crate::config_dir().is_some_and(|config| parent.starts_with(config))).then_some(parent)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(projects: &[(&str, bool)], locations: &[&str]) -> TrustedPaths {
        TrustedPaths {
            folders: TrustedFolders {
                projects: projects.iter().map(|(path, trusted)| (MachinePathBuf::from(path), *trusted)).collect(),
                locations: locations.iter().map(MachinePathBuf::from).collect(),
                worktrees: BTreeSet::from([MachinePathBuf::from("/work/app/.git")]),
            },
            asked: BTreeSet::from([MachinePathBuf::from("/asked")]),
        }
    }

    #[test]
    fn the_nearest_answer_applies() {
        let paths = paths(&[("/work", true), ("/work/odd", false), ("/work/odd/fine", true)], &[]);
        assert_eq!(paths.state(MachinePath::new("/work/app")), TrustedState::Yes);
        assert_eq!(paths.state(MachinePath::new("/work/odd/src/main.rs")), TrustedState::No);
        assert_eq!(paths.state(MachinePath::new("/work/odd/fine")), TrustedState::Yes);
        // Folders, not text: `/workshop` isn't in `/work`.
        assert_eq!(paths.state(MachinePath::new("/workshop")), TrustedState::Unsure);
    }

    #[test]
    fn an_answer_wins_over_a_trusted_location() {
        let paths = paths(&[("/work/odd", false)], &["/work"]);
        assert_eq!(paths.state(MachinePath::new("/work/app")), TrustedState::Yes);
        assert_eq!(paths.state(MachinePath::new("/work/odd")), TrustedState::No);
        assert_eq!(paths.state(MachinePath::new("/other")), TrustedState::Unsure);
    }

    #[test]
    fn a_worktree_is_not_trusted_with_the_folder_it_is_in() {
        let folder = tempfile::tempdir().expect("a folder");
        let write = |path: &str, text: &str| {
            let path = folder.path().join(path);
            std::fs::create_dir_all(path.parent().expect("a folder")).expect("it is made");
            std::fs::write(path, text).expect("it is written");
        };
        // As git makes one in the project's folder.
        write("app/.git/worktrees/review/commondir", "../..\n");
        write("app/.git/worktrees/review/gitdir", "../../../trees/review/.git\n");
        write("app/trees/review/.git", "gitdir: ../../.git/worktrees/review\n");
        // A submodule is part of the project.
        write("app/part/.git", "gitdir: ../.git/modules/part\n");
        write("app/.git/modules/part/HEAD", "ref: refs/heads/main\n");
        // Another folder that claims to be the same worktree.
        write("other/.git", "gitdir: ../app/.git/worktrees/review\n");
        let path = |name: &str| dunce::canonicalize(folder.path()).expect("it is there").join(name);
        let mut paths = TrustedPaths::default();
        paths.folders.projects.insert(path("app").into(), true);
        let states = |paths: &TrustedPaths| {
            ["app/src", "app/part/src", "app/trees/review/src", "other"].map(|name| paths.state(MachinePath::new(&path(name))))
        };
        use TrustedState::{No, Unsure, Yes};
        assert_eq!(states(&paths), [Yes, Yes, Unsure, Unsure]);
        paths.folders.worktrees.insert(path("app/.git").into());
        assert_eq!(states(&paths), [Yes, Yes, Yes, Unsure]);
        // An answer for the worktree itself counts more.
        paths.folders.projects.insert(path("app/trees/review").into(), false);
        assert_eq!(states(&paths), [Yes, Yes, No, Unsure]);
        // As before one in a trusted folder is trusted.
        let mut paths = TrustedPaths::default();
        paths.folders.locations.push(path("").into());
        assert_eq!(states(&paths), [Yes; 4]);
    }

    #[test]
    fn the_answers_are_read_back_as_written() {
        let paths = paths(&[("/a", true), ("/b", false)], &["/c"]);
        assert_eq!(TrustedPaths::from_json(&paths.to_json()), paths);
        assert_eq!(TrustedPaths::from_json(&json!({ "projects": { "/a": "yes" } })), TrustedPaths::default());
    }
}
