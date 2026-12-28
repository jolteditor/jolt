//! Which project opens when none is named.

use std::path::{Path, PathBuf};

/// The folder Jolt was started in, if someone chose it, or else the project that was in front last
/// (`GeneralSettings.isReopenLastProject`). None if there isn't any yet, or all were closed.
pub fn project() -> Option<PathBuf> {
    let folder = std::env::current_dir().ok().and_then(|folder| chosen(&folder));
    let recent = || jolt_settings::recent_projects::recent_projects().into_iter().map(|project| project.path).collect();
    let last = || jolt_workbench::last_open().unwrap_or_else(recent);
    folder.or_else(|| last().into_iter().find(|path| path.is_dir()))
}

/// The folder that Jolt was started in, if someone chose it.
pub fn chosen(folder: &Path) -> Option<PathBuf> {
    let program = std::env::current_exe().ok();
    let program = program.as_deref().and_then(Path::parent);
    is_chosen(folder, std::env::home_dir().as_deref(), program).then(|| folder.to_owned())
}

/// Not where an app is started without a terminal: `/` from the Dock, the home folder from a Linux desktop, and the
/// program's own from the Start menu.
fn is_chosen(folder: &Path, home: Option<&Path>, program: Option<&Path>) -> bool {
    folder.parent().is_some() && Some(folder) != home && Some(folder) != program
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_chosen_folder_is_a_project() {
        let root = Path::new(if cfg!(windows) { "C:\\" } else { "/" });
        let [home, program, project] = ["home", "home/programs/jolt", "home/project"].map(|path| root.join(path));
        let is_chosen = |folder: &Path| is_chosen(folder, Some(&home), Some(&program));
        assert!(is_chosen(&project));
        assert!(!is_chosen(root) && !is_chosen(&home) && !is_chosen(&program));
    }
}
