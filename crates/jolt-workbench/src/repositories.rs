//! The Git repositories on this computer, for a Jolt that has no projects yet.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

/// A repository that was found.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Found {
    pub path: PathBuf,
    pub branch: Option<String>,
    /// When Git last changed something in it, in seconds since the epoch.
    pub changed: i64,
}

/// How far below the home folder to look.
const DEPTH: usize = 4;
/// How long to look at most: what is found by then has to do.
const TIME: Duration = Duration::from_secs(5);
/// How many to list.
const MOST: usize = 50;

/// macOS asks the user before a program may look into the first three. The others have no projects either.
const SKIPPED_AT_HOME: [&str; 9] =
    ["Desktop", "Documents", "Downloads", "Library", "Movies", "Music", "Pictures", "Public", "Applications"];
/// What tools fill with folders.
const SKIPPED: [&str; 6] = ["node_modules", "target", "vendor", "build", "dist", "venv"];

/// The repositories below `home`, the last changed first. It takes a while.
pub(crate) fn find(home: &Path) -> Vec<Found> {
    let end = Instant::now() + TIME;
    let mut found = Vec::new();
    // Level by level, so that the near ones are there if the time isn't enough.
    let mut level = vec![home.to_owned()];
    for depth in 0..DEPTH {
        let mut next = Vec::new();
        for folder in &level {
            if Instant::now() > end {
                log::info!("not all folders were searched for repositories");
                break;
            }
            let Ok(entries) = std::fs::read_dir(folder) else { continue };
            for entry in entries.flatten() {
                // Links could lead anywhere, also back.
                if !entry.file_type().is_ok_and(|kind| kind.is_dir()) || is_skipped(&entry.file_name().to_string_lossy(), depth == 0) {
                    continue;
                }
                match repository(entry.path()) {
                    Ok(repository) => found.push(repository),
                    Err(folder) => next.push(folder),
                }
            }
        }
        level = next;
    }
    found.sort_by(|a, b| b.changed.cmp(&a.changed).then_with(|| a.path.cmp(&b.path)));
    found.truncate(MOST);
    found
}

fn is_skipped(name: &str, at_home: bool) -> bool {
    let documents = cfg!(any(target_os = "macos", target_os = "windows"));
    name.starts_with('.') || SKIPPED.contains(&name) || (at_home && documents && SKIPPED_AT_HOME.contains(&name))
}

/// The repository in `folder`, or the folder again.
fn repository(folder: PathBuf) -> Result<Found, PathBuf> {
    if !folder.join(".git").exists() {
        return Err(folder);
    }
    let Some(repository) = jolt_git::Repository::locate(&folder) else { return Err(folder) };
    let modified = |name: &str| {
        let time = std::fs::metadata(repository.git_dir().join(name)).and_then(|file| file.modified()).ok()?;
        Some(time.duration_since(UNIX_EPOCH).ok()?.as_secs() as i64)
    };
    let changed = ["index", "HEAD", "logs/HEAD"].into_iter().filter_map(modified).max().unwrap_or(0);
    Ok(Found { branch: repository.current_branch(), changed, path: folder })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repositories_are_found_below_the_home_folder() {
        let home = tempfile::tempdir().expect("a folder");
        let repository = |path: &str, branch: &str, changed: u64| {
            let git = home.path().join(path).join(".git");
            std::fs::create_dir_all(&git).expect("a folder");
            let head = std::fs::File::create(git.join("HEAD")).expect("a file");
            std::io::Write::write_all(&mut &head, format!("ref: refs/heads/{branch}\n").as_bytes()).expect("it is written");
            head.set_modified(UNIX_EPOCH + Duration::from_secs(changed)).expect("the time is set");
        };
        repository("Projects/older", "main", 1_000);
        repository("Projects/newer", "a/b", 2_000);
        repository("one", "main", 1_500);
        for skipped in ["Projects/newer/inner", "node_modules/package", ".cache/clone", "a/b/c/d/too-deep"] {
            repository(skipped, "main", 3_000);
        }
        std::fs::create_dir_all(home.path().join("Projects/no repository")).expect("a folder");
        let found = find(home.path());
        let found: Vec<_> = found
            .iter()
            .map(|found| (found.path.strip_prefix(home.path()).expect("it is in there"), found.branch.as_deref(), found.changed))
            .collect();
        let expected = [("Projects/newer", "a/b", 2_000), ("one", "main", 1_500), ("Projects/older", "main", 1_000)];
        assert_eq!(found, expected.map(|(path, branch, changed)| (Path::new(path), Some(branch), changed)));
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    #[test]
    fn folders_that_the_system_guards_are_left_alone() {
        assert!(is_skipped("Documents", true) && !is_skipped("Documents", false));
    }
}
