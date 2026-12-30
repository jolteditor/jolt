//! The files that are open in the Scratch window but aren't scratch files: those opened alone, from the system's file manager or a
//! terminal, that are in no open project. They stay where they are on the disk, and in the list until they are taken off it.

use std::path::{Path, PathBuf};

use jolt_settings::AppProperties;
use jolt_ui::advanced_settings::MAX_RECENT_FILES;

use crate::project_view::scratch_dir;

const PROPERTY: &str = "scratch.openedFiles";

/// Their node in the Project view.
pub(crate) const NAME: &str = "Opened Files";
/// `AllIcons.Actions.ListFiles`.
pub(crate) const ICON: &str = "expui/general/listFiles.svg";
/// The action that takes files off the list.
pub(crate) const REMOVE: &str = "Scratch.RemoveFromOpenedFiles";
pub(crate) const REMOVE_TEXT: &str = "Remove from Opened Files";

/// The newest first, also those that are gone.
pub(crate) fn listed() -> Vec<PathBuf> {
    let stored = AppProperties::get(PROPERTY);
    let files = stored.as_ref().and_then(|stored| stored.as_array()).map(Vec::as_slice).unwrap_or_default();
    files.iter().filter_map(|file| Some(PathBuf::from(file.as_str()?))).collect()
}

fn store(files: &[PathBuf]) {
    AppProperties::set(PROPERTY, files.iter().map(|file| file.to_string_lossy()).collect());
}

/// Puts files that aren't in the list at its top, the last one first.
pub(crate) fn add(new: impl IntoIterator<Item = PathBuf>) {
    let mut files = listed();
    for file in new {
        if !files.contains(&file) {
            files.insert(0, file);
        }
    }
    files.truncate(MAX_RECENT_FILES.most());
    store(&files);
}

pub(crate) fn remove(gone: &[PathBuf]) {
    let mut files = listed();
    files.retain(|file| !gone.contains(file));
    store(&files);
}

/// The files after others, or folders that they are in, have been moved or renamed. One that is a scratch file now isn't in the list.
fn after(files: Vec<PathBuf>, moves: &[(PathBuf, PathBuf)], scratches: Option<&Path>) -> Vec<PathBuf> {
    let mut moved: Vec<PathBuf> = Vec::new();
    for file in files {
        let new = moves.iter().find_map(|(old, new)| {
            let rest = file.strip_prefix(old).ok()?;
            Some(if rest.as_os_str().is_empty() { new.clone() } else { new.join(rest) })
        });
        let file = new.unwrap_or(file);
        if !moved.contains(&file) && !scratches.is_some_and(|scratches| file.starts_with(scratches)) {
            moved.push(file);
        }
    }
    moved
}

pub(crate) fn relocated(moves: &[(PathBuf, PathBuf)]) {
    store(&after(listed(), moves, scratch_dir().as_deref()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_followed() {
        let paths = |paths: &[&str]| paths.iter().map(PathBuf::from).collect::<Vec<_>>();
        let moves = [("/a/old.txt", "/a/new.txt"), ("/b", "/c"), ("/d/e.txt", "/scratches/e.txt")];
        let moves = moves.map(|(old, new)| (PathBuf::from(old), PathBuf::from(new)));
        let files = paths(&["/a/new.txt", "/a/old.txt", "/b/x/y.txt", "/bb.txt", "/d/e.txt"]);
        assert_eq!(after(files, &moves, Some(Path::new("/scratches"))), paths(&["/a/new.txt", "/c/x/y.txt", "/bb.txt"]));
    }
}
