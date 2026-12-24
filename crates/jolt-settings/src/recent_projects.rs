// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/RecentProjectsManagerBase.kt
// - platform/platform-impl/src/com/intellij/ide/RecentProjectMetaInfo.kt

//! The projects opened before (`RecentProjectsManagerBase`), most recently opened first, kept in
//! the configuration directory's `recentProjects.json`.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

const FILE: &str = "recentProjects.json";

/// `ide.max.recent.projects`.
const MAX_PROJECTS: usize = 50;

/// A recent project (`RecentProjectMetaInfo`): its path and when it was last activated.
#[derive(Clone, Debug, PartialEq)]
pub struct RecentProject {
    pub path: PathBuf,
    /// `activationTimestamp`, in milliseconds since the epoch.
    pub activation_timestamp: u64,
}

fn file() -> Option<PathBuf> {
    crate::storage::config_dir().map(|dir| dir.join(FILE))
}

/// The recent projects, the most recently activated first (`getRecentPaths`).
pub fn recent_projects() -> Vec<RecentProject> {
    let Some(text) = file().and_then(|file| std::fs::read_to_string(file).ok()) else { return Vec::new() };
    let Ok(Value::Array(entries)) = serde_json::from_str::<Value>(&text) else { return Vec::new() };
    let mut projects: Vec<RecentProject> = entries
        .iter()
        .filter_map(|entry| {
            let path = entry.get("path")?.as_str()?;
            let activation_timestamp = entry.get("activationTimestamp").and_then(Value::as_u64).unwrap_or(0);
            Some(RecentProject { path: PathBuf::from(path), activation_timestamp })
        })
        .collect();
    projects.sort_by(|a, b| b.activation_timestamp.cmp(&a.activation_timestamp));
    projects
}

/// `projectOpened`: the project at `path` becomes the most recently activated.
pub fn project_opened(path: &Path) {
    let mut projects = recent_projects();
    projects.retain(|project| project.path != path);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_millis() as u64);
    projects.insert(0, RecentProject { path: path.to_path_buf(), activation_timestamp: now });
    // `trimRecentProjects`.
    projects.truncate(MAX_PROJECTS);
    save(&projects);
}

/// `removePath`: forgets the project at `path`.
pub fn remove(path: &Path) {
    let mut projects = recent_projects();
    projects.retain(|project| project.path != path);
    save(&projects);
}

fn save(projects: &[RecentProject]) {
    let Some(file) = file() else { return };
    let entries: Vec<Value> = projects
        .iter()
        .map(|project| json!({ "path": project.path.to_string_lossy(), "activationTimestamp": project.activation_timestamp }))
        .collect();
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(error) = std::fs::write(&file, serde_json::to_string_pretty(&entries).unwrap_or_default()) {
        log::error!("cannot save the recent projects to {}: {error}", file.display());
    }
}
