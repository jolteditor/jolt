// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/trustedProjects/TrustedProjects.kt
// - platform/platform-impl/src/com/intellij/ide/impl/TrustedPaths.kt
// - platform/platform-impl/src/com/intellij/ide/impl/TrustedPathsSettings.kt

//! Which projects the user trusts: what runs code from a project's folder (Git with the
//! repository's configuration, language servers) runs only in a trusted one. The answers are kept
//! in `trusted-paths.json` in the configuration directory (`trusted-paths.xml`), and can be read
//! from any thread.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use gpui::{App, BorrowAppContext as _};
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
    /// The answers given for projects, by their folders.
    projects: BTreeMap<PathBuf, bool>,
    /// The folders whose projects are all trusted.
    locations: Vec<PathBuf>,
    /// The projects that the user was asked about. Jolt's own: they can leave the question open.
    asked: BTreeSet<PathBuf>,
}

impl TrustedPaths {
    fn from_json(value: &Value) -> Self {
        let projects = value["projects"].as_object().into_iter().flatten();
        let folders = |key: &str| value[key].as_array().into_iter().flatten().filter_map(Value::as_str).map(PathBuf::from);
        Self {
            projects: projects.filter_map(|(path, trusted)| Some((PathBuf::from(path), trusted.as_bool()?))).collect(),
            locations: folders("locations").collect(),
            asked: folders("asked").collect(),
        }
    }

    fn to_json(&self) -> Value {
        let projects: serde_json::Map<String, Value> =
            self.projects.iter().map(|(path, trusted)| (path.to_string_lossy().into_owned(), json!(trusted))).collect();
        let locations: Vec<_> = self.locations.iter().map(|path| path.to_string_lossy()).collect();
        let asked: Vec<_> = self.asked.iter().map(|path| path.to_string_lossy()).collect();
        json!({ "projects": projects, "locations": locations, "asked": asked })
    }

    /// `getProjectTrustedState`: the answer for the project or the nearest folder above it that
    /// has one, then whether it is in a trusted location.
    fn state(&self, path: &Path) -> TrustedState {
        if let Some(trusted) = path.ancestors().find_map(|folder| self.projects.get(folder)) {
            return if *trusted { TrustedState::Yes } else { TrustedState::No };
        }
        if self.locations.iter().any(|location| path.starts_with(location)) { TrustedState::Yes } else { TrustedState::Unsure }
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

fn file() -> Option<PathBuf> {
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

/// `getProjectTrustedState`.
pub fn state(path: &Path) -> TrustedState {
    PATHS.read().unwrap_or_else(|e| e.into_inner()).as_ref().map_or(TrustedState::Yes, |paths| paths.state(path))
}

/// `isProjectTrusted`, for a project or a file in it.
pub fn is_trusted(path: &Path) -> bool {
    state(path) == TrustedState::Yes
}

/// Whether the user hasn't said if they trust the project at `path`, and hasn't been asked.
pub fn is_new(path: &Path) -> bool {
    let paths = PATHS.read().unwrap_or_else(|e| e.into_inner());
    paths.as_ref().is_some_and(|paths| paths.state(path) == TrustedState::Unsure && !paths.asked.contains(path))
}

/// The user is asked about the project at `path`, which happens by itself only once.
pub fn set_asked(path: &Path, cx: &mut App) {
    change(cx, |paths| _ = paths.asked.insert(path.to_owned()));
}

/// `setProjectTrusted`: records the user's answer for the project at `path`.
pub fn set_trusted(path: &Path, trusted: bool, cx: &mut App) {
    change(cx, |paths| {
        paths.projects.insert(path.to_owned(), trusted);
        paths.asked.remove(path);
    });
}

/// `TrustedPathsSettings.addTrustedPath`: trusts every project under `path`.
pub fn add_location(path: &Path, cx: &mut App) {
    change(cx, |paths| {
        if !paths.locations.iter().any(|location| location == path) {
            paths.locations.push(path.to_owned());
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
pub fn offered_location(project: &Path) -> Option<&Path> {
    let parent = project.parent()?;
    (!crate::config_dir().is_some_and(|config| parent.starts_with(config))).then_some(parent)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(projects: &[(&str, bool)], locations: &[&str]) -> TrustedPaths {
        TrustedPaths {
            projects: projects.iter().map(|(path, trusted)| (PathBuf::from(path), *trusted)).collect(),
            locations: locations.iter().map(PathBuf::from).collect(),
            asked: BTreeSet::from([PathBuf::from("/asked")]),
        }
    }

    #[test]
    fn the_nearest_answer_applies() {
        let paths = paths(&[("/work", true), ("/work/odd", false), ("/work/odd/fine", true)], &[]);
        assert_eq!(paths.state(Path::new("/work/app")), TrustedState::Yes);
        assert_eq!(paths.state(Path::new("/work/odd/src/main.rs")), TrustedState::No);
        assert_eq!(paths.state(Path::new("/work/odd/fine")), TrustedState::Yes);
        // Folders, not text: `/workshop` isn't in `/work`.
        assert_eq!(paths.state(Path::new("/workshop")), TrustedState::Unsure);
    }

    #[test]
    fn an_answer_wins_over_a_trusted_location() {
        let paths = paths(&[("/work/odd", false)], &["/work"]);
        assert_eq!(paths.state(Path::new("/work/app")), TrustedState::Yes);
        assert_eq!(paths.state(Path::new("/work/odd")), TrustedState::No);
        assert_eq!(paths.state(Path::new("/other")), TrustedState::Unsure);
    }

    #[test]
    fn the_answers_are_read_back_as_written() {
        let paths = paths(&[("/a", true), ("/b", false)], &["/c"]);
        assert_eq!(TrustedPaths::from_json(&paths.to_json()), paths);
        assert_eq!(TrustedPaths::from_json(&json!({ "projects": { "/a": "yes" } })), TrustedPaths::default());
    }
}
