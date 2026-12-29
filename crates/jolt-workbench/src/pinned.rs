//! The projects that always stay in the list, at its top and in an order of their own, open or not.

use std::path::{Path, PathBuf};

use jolt_settings::AppProperties;

const PROPERTY: &str = "projects.pinned";

pub(crate) fn pinned() -> Vec<PathBuf> {
    let stored = AppProperties::get(PROPERTY);
    let roots = stored.as_ref().and_then(|stored| stored.as_array()).map(Vec::as_slice).unwrap_or_default();
    // A worktree has its place below the repository's own folder.
    let owner = |root: PathBuf| jolt_git::LinkedWorktree::at(&root).and_then(|worktree| worktree.main_folder()).unwrap_or(root);
    let mut pinned: Vec<PathBuf> = Vec::new();
    for root in roots.iter().filter_map(|root| Some(owner(PathBuf::from(root.as_str()?)))) {
        if !pinned.contains(&root) {
            pinned.push(root);
        }
    }
    pinned
}

fn store(roots: &[PathBuf]) {
    AppProperties::set(PROPERTY, roots.iter().map(|root| root.to_string_lossy()).collect());
}

/// Pins a project after the others, or takes it from them.
pub(crate) fn set_pinned(root: &Path, on: bool) {
    let mut roots = pinned();
    roots.retain(|pinned| pinned != root);
    if on {
        roots.push(root.to_owned());
    }
    store(&roots);
}

/// Puts a pinned project above or `below` another one. Whether both are pinned.
pub(crate) fn move_pinned(root: &Path, other: &Path, below: bool) -> bool {
    let mut roots = pinned();
    if !roots.iter().any(|pinned| pinned == root) || !roots.iter().any(|pinned| pinned == other) {
        return false;
    }
    if root != other {
        roots.retain(|pinned| pinned != root);
        let place = roots.iter().position(|pinned| pinned == other).unwrap_or(0);
        roots.insert(place + usize::from(below), root.to_owned());
        store(&roots);
    }
    true
}
