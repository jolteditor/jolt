// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/RecentProjectsManagerBase.kt
// - platform/platform-impl/src/com/intellij/ide/RecentProjectMetaInfo.kt

//! The projects opened before (`RecentProjectsManagerBase`), most recently opened first, kept in
//! the configuration directory's `recentProjects.json`.

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use jolt_util::machine_path::{MachinePath, MachinePathBuf};
use serde_json::{Value, json};

use crate::worktrees::WorktreeOf;

const FILE: &str = "recentProjects.json";

/// A recent project (`RecentProjectMetaInfo`): its path and when it was last activated.
#[derive(Clone, Debug, PartialEq)]
pub struct RecentProject {
    pub path: MachinePathBuf,
    /// `activationTimestamp`, in milliseconds since the epoch.
    pub activation_timestamp: u64,
    /// Whether it is a worktree beside the repository's own folder. Jolt's own.
    is_worktree: bool,
    /// What it is a worktree of, for one on a server. On this computer the folder tells.
    worktree_of: Option<WorktreeOf>,
}

fn file() -> Option<std::path::PathBuf> {
    crate::storage::config_dir().map(|dir| dir.join(FILE))
}

/// The recent projects, the most recently activated first (`getRecentPaths`). A worktree whose folder is gone isn't one any more: git or
/// an agent deleted it.
pub fn recent_projects() -> Vec<RecentProject> {
    let text = file().and_then(|file| std::fs::read_to_string(file).ok());
    let mut projects = text.map_or_else(Vec::new, |text| read(&text));
    projects.retain(|project| !project.is_worktree || project.path.as_local().is_none_or(std::path::Path::exists));
    projects
}

fn read(text: &str) -> Vec<RecentProject> {
    let Ok(Value::Array(entries)) = serde_json::from_str::<Value>(text) else { return Vec::new() };
    let mut projects: Vec<RecentProject> = entries
        .iter()
        .filter_map(|entry| {
            let path = entry.get("path")?.as_str()?;
            let activation_timestamp = entry.get("activationTimestamp").and_then(Value::as_u64).unwrap_or(0);
            let is_worktree = entry.get("isWorktree").and_then(Value::as_bool).unwrap_or(false);
            let folder = |value: &Value| value.as_str().map(MachinePathBuf::from);
            let worktree_of = entry.get("worktreeOf").map(|of| WorktreeOf { shared: folder(&of["shared"]), main: folder(&of["main"]) });
            Some(RecentProject { path: MachinePathBuf::from(path), activation_timestamp, is_worktree, worktree_of })
        })
        .collect();
    projects.sort_by(|a, b| b.activation_timestamp.cmp(&a.activation_timestamp));
    projects
}

/// `projectOpened`: the project at `path` becomes the most recently activated.
pub fn project_opened(path: &MachinePath) {
    // The scratch files' folder isn't a project, though it opens as one.
    if crate::scratch_folder().is_some_and(|scratches| path.as_local() == Some(&scratches)) {
        return;
    }
    let mut projects = recent_projects();
    projects.retain(|project| project.path != path);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_millis() as u64);
    let mut project = RecentProject { path: path.to_path_buf(), activation_timestamp: now, is_worktree: false, worktree_of: None };
    project.find_worktree();
    projects.insert(0, project);
    // `trimRecentProjects`.
    projects.truncate(jolt_ui::advanced_settings::MAX_RECENT_PROJECTS.most());
    save(&projects);
}

impl RecentProject {
    fn find_worktree(&mut self) {
        self.is_worktree = crate::worktrees::shared_by(&self.path).is_some();
        self.worktree_of = crate::worktrees::told_of(&self.path);
    }
}

/// The worktrees on servers among the projects.
pub(crate) fn worktrees() -> HashMap<MachinePathBuf, WorktreeOf> {
    recent_projects().into_iter().filter_map(|project| Some((project.path, project.worktree_of?))).collect()
}

/// It is known now whether the project at `path` is a worktree.
pub(crate) fn worktree_told(path: &MachinePath) {
    let mut projects = recent_projects();
    if let Some(project) = projects.iter_mut().find(|project| project.path == path) {
        project.find_worktree();
        save(&projects);
    }
}

/// `removePath`: forgets the project at `path`.
pub fn remove(path: &MachinePath) {
    let mut projects = recent_projects();
    projects.retain(|project| project.path != path);
    save(&projects);
}

fn save(projects: &[RecentProject]) {
    let Some(file) = file() else { return };
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(error) = std::fs::write(&file, written(projects)) {
        log::error!("cannot save the recent projects to {}: {error}", file.display());
    }
}

fn written(projects: &[RecentProject]) -> String {
    let entry = |project: &RecentProject| {
        let mut entry = json!({ "path": project.path.to_stored(), "activationTimestamp": project.activation_timestamp });
        if project.is_worktree {
            entry["isWorktree"] = true.into();
        }
        if let Some(of) = &project.worktree_of {
            let folder = |folder: &Option<MachinePathBuf>| folder.as_ref().map(|folder| folder.to_stored().into_owned());
            entry["worktreeOf"] = json!({ "shared": folder(&of.shared), "main": folder(&of.main) });
        }
        entry
    };
    serde_json::to_string_pretty(&projects.iter().map(entry).collect::<Vec<_>>()).unwrap_or_default()
}

#[cfg(test)]
#[test]
fn projects_are_read_as_they_were_written() {
    let project = |path: &str, activation_timestamp, is_worktree| RecentProject {
        path: path.into(),
        activation_timestamp,
        is_worktree,
        worktree_of: None,
    };
    let mut projects = [project("/b", 2, true), project("/a", 1, false), project("ssh://build/b", 0, true)];
    projects[2].worktree_of = Some(WorktreeOf { shared: Some("ssh://build/a/.git".into()), main: None });
    assert_eq!(read(&written(&projects)), projects);
    assert_eq!(read(r#"[{ "path": "/a", "activationTimestamp": 1 }, { "path": "/c", "activationTimestamp": 3 }]"#)[1], projects[1]);
}
