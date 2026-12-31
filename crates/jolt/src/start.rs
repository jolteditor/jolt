//! Which projects a start is about.

use std::path::{Path, PathBuf};

use jolt_util::machine_path::{MachinePath, MachinePathBuf};
use jolt_workbench::LastOpen;

/// Whether a project can open. One on a server says so itself once the server is reached.
fn is_there(root: &MachinePath) -> bool {
    root.as_local().is_none_or(Path::is_dir)
}

/// The projects that were open last (`GeneralSettings.isReopenLastProject`), as far as their folders are there. `named` are those
/// that the Jolt before this one had open, if it told, the one in front first.
pub fn last(named: Vec<MachinePathBuf>) -> LastOpen {
    // One that didn't keep them yet has only the project used last.
    let recent = || {
        let recent = jolt_settings::recent_projects::recent_projects().into_iter().map(|project| project.path);
        let folders: Vec<_> = recent.filter(|path| is_there(path)).take(1).collect();
        LastOpen { front: folders.first().cloned(), folders }
    };
    let last = restored(jolt_workbench::last_open(), named).unwrap_or_else(recent);
    let folders: Vec<_> = last.folders.into_iter().filter(|folder| is_there(folder)).collect();
    LastOpen { front: last.front.filter(|front| folders.contains(front)).or_else(|| folders.first().cloned()), folders }
}

/// The projects of `kept`, in the order of their list, unless others are `named`.
fn restored(kept: Option<LastOpen>, named: Vec<MachinePathBuf>) -> Option<LastOpen> {
    let Some(front) = named.first().cloned() else { return kept };
    let folders =
        kept.map(|kept| kept.folders).filter(|kept| kept.len() == named.len() && named.iter().all(|folder| kept.contains(folder)));
    Some(LastOpen { folders: folders.unwrap_or(named.into_iter().collect()), front: Some(front) })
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
    fn named_projects_keep_the_order_of_the_list() {
        let last = |folders: &[&str], front: &str| {
            Some(LastOpen { folders: folders.iter().map(MachinePathBuf::from).collect(), front: (!front.is_empty()).then(|| front.into()) })
        };
        let named = |names: &[&str]| names.iter().map(MachinePathBuf::from).collect::<Vec<_>>();
        assert_eq!(restored(last(&["a", "b", "c"], "a"), named(&["b", "a", "c"])), last(&["a", "b", "c"], "b"));
        // A Jolt that doesn't keep the list has closed one since.
        assert_eq!(restored(last(&["a", "b", "c"], "a"), named(&["c", "a"])), last(&["c", "a"], "c"));
        assert_eq!(restored(None, named(&["b", "a"])), last(&["b", "a"], "b"));
        assert_eq!(restored(last(&["a", "b"], "b"), Vec::new()), last(&["a", "b"], "b"));
        assert_eq!(restored(None, Vec::new()), None);
    }

    #[test]
    fn only_a_chosen_folder_is_a_project() {
        let root = Path::new(if cfg!(windows) { "C:\\" } else { "/" });
        let [home, program, project] = ["home", "home/programs/jolt", "home/project"].map(|path| root.join(path));
        let is_chosen = |folder: &Path| is_chosen(folder, Some(&home), Some(&program));
        assert!(is_chosen(&project));
        assert!(!is_chosen(root) && !is_chosen(&home) && !is_chosen(&program));
    }
}
